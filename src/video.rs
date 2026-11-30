//! Artemis v1 Video Data DATAGRAMs for one streaming session and media epoch.
//! Systematic RS parity and frame-scoped shard sizes are negotiated independently.

#[cfg(feature = "c-api")]
mod ffi;
pub mod receive;
use crate::shard::VideoHeader;

pub const CAP_VIDEO_RS_FEC: u64 = 1 << 11;
pub const CAP_FRAME_SCOPED_VIDEO_SHARDS: u64 = 1 << 12;

const DATA_CHANNEL: u8 = 0x01;
const KEY_FRAME: u8 = 0x01;
const START_OF_FRAME: u8 = 0x02;
const END_OF_FRAME: u8 = 0x04;
const HEADER_BYTES: usize = crate::HEADER_LEN + VideoHeader::LEN;
const MAX_DATA_SHARDS: usize = 255;
const MAX_BLOCKS: usize = 64;
const MAX_ACCESS_UNIT_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoError {
    InvalidContext,
    EmptyFrame,
    FrameTooLarge,
    FrameIdExhausted,
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidContext => "invalid video epoch or coding shard size",
            Self::EmptyFrame => "empty video access unit",
            Self::FrameTooLarge => "access unit exceeds the v1 frame limit",
            Self::FrameIdExhausted => "video frame ID space exhausted",
        })
    }
}

impl std::error::Error for VideoError {}

pub struct VideoPacketizer {
    session_wire_id: u32,
    media_epoch: u32,
    codec_generation: u32,
    coding_shard_bytes: u16,
    maximum_shard_bytes: u16,
    dynamic_shards: bool,
    next_frame_id: u32,
    next_sequence: u32,
    next_parity_sequence: u32,
    fec_percent: u8,
}

impl VideoPacketizer {
    /// The negotiated coding-shard size plus 40 bytes must fit the live
    /// complete QUIC DATAGRAM payload budget at the caller.
    pub fn new(
        session_wire_id: u32,
        media_epoch: u32,
        codec_generation: u32,
        coding_shard_bytes: u16,
    ) -> Result<Self, VideoError> {
        if session_wire_id == 0
            || media_epoch == 0
            || codec_generation == 0
            || !(512..=65_488).contains(&coding_shard_bytes)
            || !coding_shard_bytes.is_multiple_of(16)
        {
            return Err(VideoError::InvalidContext);
        }
        Ok(Self {
            session_wire_id,
            media_epoch,
            codec_generation,
            coding_shard_bytes,
            maximum_shard_bytes: coding_shard_bytes,
            dynamic_shards: false,
            next_frame_id: 1,
            next_sequence: 0,
            next_parity_sequence: 0,
            fec_percent: 0,
        })
    }

    pub fn with_fec(mut self, percent: u8) -> Result<Self, VideoError> {
        self.set_fec_percent(percent)?;
        Ok(self)
    }

    pub fn set_fec_percent(&mut self, percent: u8) -> Result<(), VideoError> {
        if percent > 25 {
            return Err(VideoError::InvalidContext);
        }
        self.fec_percent = percent;
        Ok(())
    }

    pub fn datagram_len(&self) -> usize {
        HEADER_BYTES + usize::from(self.coding_shard_bytes)
    }

    pub fn with_dynamic_shards(mut self, enabled: bool) -> Self {
        self.dynamic_shards = enabled;
        self
    }

    pub fn fec_percent(&self) -> u8 {
        self.fec_percent
    }

    /// Select the size for the next frame. Already packetized frames retain their size.
    /// A fixed-size receiver must wait if its negotiated datagrams no longer fit.
    pub fn update_datagram_limit(&mut self, live: usize) -> bool {
        if self.dynamic_shards {
            let available = live
                .saturating_sub(HEADER_BYTES)
                .min(usize::from(self.maximum_shard_bytes));
            if available < 512 {
                return false;
            }
            self.coding_shard_bytes = (available / 16 * 16) as u16;
        }
        self.datagram_len() <= live
    }

    pub fn max_access_unit_len(&self) -> usize {
        let max_data = MAX_DATA_SHARDS * 100 / (100 + usize::from(self.fec_percent));
        (MAX_BLOCKS * max_data * (usize::from(self.coding_shard_bytes) - 2))
            .min(MAX_ACCESS_UNIT_BYTES)
    }

    /// An encoder submission consumes an ID even if the host cannot send it.
    pub fn reserve_frame_id(&mut self) -> Result<u32, VideoError> {
        let frame_id = self.next_frame_id;
        if frame_id > i32::MAX as u32 {
            return Err(VideoError::FrameIdExhausted);
        }
        self.next_frame_id += 1;
        Ok(frame_id)
    }

    /// Split a single Annex-B access unit (including its parameter sets on
    /// IDR) into ordered, independently owned QUIC DATAGRAM payloads. A frame
    /// reserves its ID and sequence interval once, even when abandoned mid-send.
    pub fn packetize(
        &mut self,
        access_unit: Vec<u8>,
        key_frame: bool,
    ) -> Result<FramePackets, VideoError> {
        if access_unit.is_empty() {
            return Err(VideoError::EmptyFrame);
        }
        let coding_size = self.coding_shard_bytes;
        let shard_count = access_unit.len().div_ceil(usize::from(coding_size) - 2);
        let max_data = MAX_DATA_SHARDS * 100 / (100 + usize::from(self.fec_percent));
        let block_count = shard_count.div_ceil(max_data);
        if block_count > MAX_BLOCKS || access_unit.len() > MAX_ACCESS_UNIT_BYTES {
            return Err(VideoError::FrameTooLarge);
        }
        let frame_id = self.reserve_frame_id()?;
        let first_sequence = self.next_sequence;
        self.next_sequence = first_sequence.wrapping_add(shard_count as u32);
        let header = crate::DatagramHeader {
            channel: DATA_CHANNEL,
            flags: if key_frame { KEY_FRAME } else { 0 },
            session_wire_id: self.session_wire_id,
            media_epoch: self.media_epoch,
            sequence: first_sequence,
        };
        let shard = VideoHeader {
            frame_id,
            block: 0,
            blocks: block_count as u16,
            row: 0,
            data: 0,
            parity: 0,
            size: coding_size,
            generation: self.codec_generation,
        };
        let small = shard_count / block_count;
        let large_blocks = shard_count % block_count;
        let parity_count = |data: usize| (data * usize::from(self.fec_percent)).div_ceil(100);
        let parity_total = large_blocks * parity_count(small + 1)
            + (block_count - large_blocks) * parity_count(small);
        let parity_sequence = self.next_parity_sequence;
        self.next_parity_sequence = parity_sequence.wrapping_add(parity_total as u32);
        Ok(FramePackets {
            access_unit,
            header,
            shard,
            coding_size: usize::from(coding_size),
            data_sequence: first_sequence,
            parity_sequence,
            fec_percent: self.fec_percent,
            small,
            large_blocks,
            block: 0,
            row: 0,
            byte_offset: 0,
            parity: Vec::new(),
            remaining: shard_count + parity_total,
        })
    }
}

/// Data and parity DATAGRAMs, generated in block order. Parity is accumulated
/// only for the current block and only when redundancy was selected.
pub struct FramePackets {
    access_unit: Vec<u8>,
    header: crate::DatagramHeader,
    shard: VideoHeader,
    coding_size: usize,
    data_sequence: u32,
    parity_sequence: u32,
    fec_percent: u8,
    small: usize,
    large_blocks: usize,
    block: usize,
    row: usize,
    byte_offset: usize,
    parity: Vec<Vec<u8>>,
    remaining: usize,
}

impl FramePackets {
    pub fn access_unit(&self) -> &[u8] {
        &self.access_unit
    }

    pub fn frame_id(&self) -> u32 {
        self.shard.frame_id
    }

    pub fn into_access_unit(self) -> Vec<u8> {
        self.access_unit
    }
}

impl Iterator for FramePackets {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let d = self.small + usize::from(self.block < self.large_blocks);
        let p = (d * usize::from(self.fec_percent)).div_ceil(100);
        let mut wire = vec![0; HEADER_BYTES + self.coding_size];
        let mut header = self.header;
        let shard = VideoHeader {
            block: self.block as u16,
            row: self.row as u16,
            data: d as u16,
            parity: p as u16,
            ..self.shard
        };
        wire[crate::HEADER_LEN..HEADER_BYTES].copy_from_slice(&shard.encode());
        if self.row < d {
            let end = (self.byte_offset + self.coding_size - 2).min(self.access_unit.len());
            let payload = &self.access_unit[self.byte_offset..end];
            if self.byte_offset == 0 {
                header.flags |= START_OF_FRAME;
            }
            if end == self.access_unit.len() {
                header.flags |= END_OF_FRAME;
            }
            header.sequence = self.data_sequence;
            self.data_sequence = self.data_sequence.wrapping_add(1);
            wire[40..42].copy_from_slice(&(payload.len() as u16).to_be_bytes());
            wire[42..42 + payload.len()].copy_from_slice(payload);
            self.byte_offset = end;
            if self.row == 0 {
                self.parity.resize_with(p, || vec![0; self.coding_size]);
            }
            for (index, out) in self.parity.iter_mut().enumerate() {
                crate::fec::add_parity_row(out, &wire[HEADER_BYTES..], p, index, self.row);
            }
        } else {
            header.channel = 2;
            header.sequence = self.parity_sequence;
            self.parity_sequence = self.parity_sequence.wrapping_add(1);
            wire[HEADER_BYTES..].copy_from_slice(&self.parity[self.row - d]);
        }
        wire[..crate::HEADER_LEN].copy_from_slice(&header.encode());
        self.row += 1;
        if self.row == d + p {
            self.row = 0;
            self.block += 1;
            self.parity.clear();
        }
        self.remaining -= 1;
        Some(wire)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for FramePackets {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_budget_changes_between_frames_and_respects_legacy_size() {
        let mut fixed = VideoPacketizer::new(1, 2, 3, 1152).unwrap();
        assert!(!fixed.update_datagram_limit(959));
        assert_eq!(fixed.datagram_len(), 1192);
        assert!(fixed.update_datagram_limit(1192));
        let mut sender = fixed.with_dynamic_shards(true);
        let mut first = sender.packetize(vec![1; 2300], true).unwrap();
        assert_eq!(first.next().unwrap().len(), 1192);
        assert!(sender.update_datagram_limit(959));
        assert_eq!(first.next().unwrap().len(), 1192);
        assert_eq!(sender.datagram_len(), 952);
        let second = sender.packetize(vec![2; 1500], true).unwrap();
        assert!(!sender.update_datagram_limit(551));
        assert!(sender.update_datagram_limit(552));
        assert_eq!(sender.datagram_len(), 552);
        for packet in second {
            assert_eq!(packet.len(), 952);
            assert_eq!(&packet[30..32], &912u16.to_be_bytes());
        }
        assert!(sender.update_datagram_limit(usize::MAX));
        assert_eq!(sender.datagram_len(), 1192);
    }

    #[test]
    fn idr_and_predicted_frame_headers() {
        let mut sender = VideoPacketizer::new(1, 2, 3, 512).unwrap();
        let mut access_unit = vec![0xab; 511];
        access_unit[..5].copy_from_slice(&[0, 0, 0, 1, 0x65]);
        let packets: Vec<_> = sender
            .packetize(access_unit.clone(), true)
            .unwrap()
            .collect();
        assert_eq!(packets.len(), 2);
        let mut expected = [0u8; 42];
        expected[..16].copy_from_slice(&[1, 3, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0]);
        expected[16..].copy_from_slice(&[
            0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 2, 0, 0, 0, 0, 3, 0, 0, 0, 0, 1, 254,
        ]);
        assert_eq!(packets[0][..42], expected);
        assert_eq!(&packets[0][42..], &access_unit[..510]);
        assert_eq!(packets[1][1], KEY_FRAME | END_OF_FRAME);
        assert_eq!(packets[1][40..43], [0, 1, 0xab]);
        assert!(packets[1][43..].iter().all(|&b| b == 0));

        let next = sender
            .packetize(vec![0, 0, 1, 0x41], false)
            .unwrap()
            .next()
            .unwrap();
        assert_eq!(next[1], START_OF_FRAME | END_OF_FRAME);
        assert_eq!(&next[12..20], &[0, 0, 0, 2, 0, 0, 0, 2]);
    }

    #[test]
    fn video_parity_recovers_a_missing_systematic_shard() {
        let mut sender = VideoPacketizer::new(1, 1, 1, 512)
            .unwrap()
            .with_fec(25)
            .unwrap();
        let frame = (0..800).map(|i| i as u8).collect();
        let packets: Vec<_> = sender.packetize(frame, true).unwrap().collect();
        assert_eq!(packets.len(), 3);
        let parity = &packets[2];
        assert_eq!(parity[0..2], [2, KEY_FRAME]);
        assert_eq!(parity[24..30], [0, 2, 0, 2, 0, 1]);
        // d=2, p=1: parity = data[0] + data[1]/x in GF(256)/0x11d.
        for i in HEADER_BYTES..parity.len() {
            let b = packets[1][i];
            assert_eq!(
                parity[i] ^ (b >> 1) ^ (if b & 1 != 0 { 0x8e } else { 0 }),
                packets[0][i]
            );
        }
        let next = sender
            .packetize(vec![42], false)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(&next[0][12..16], &2u32.to_be_bytes());
        assert_eq!(&next[1][12..16], &1u32.to_be_bytes());
    }

    #[test]
    fn reassembles_frame_after_size_change_and_erasure() {
        use receive::{Receiver, Shard};
        let mut receiver = Receiver::new(64 * 1024, 9, 20).unwrap();
        let mut sender = VideoPacketizer::new(1, 2, 9, 1152)
            .unwrap()
            .with_fec(20)
            .unwrap()
            .with_dynamic_shards(true);
        for (i, limit) in [1192, 552].into_iter().enumerate() {
            assert!(sender.update_datagram_limit(limit));
            let mut expected: Vec<u8> = (0..3800).map(|i| (i % 251) as u8).collect();
            expected[..5].copy_from_slice(&[0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }]);
            let frames = sender.packetize(expected.clone(), i == 0).unwrap();
            let mut delivered = 0;
            let mut repaired = 0;
            for datagram in frames {
                let header = crate::DatagramHeader::decode(&datagram).unwrap();
                let h = VideoHeader::decode(&datagram[crate::HEADER_LEN..]).unwrap();
                assert_eq!(usize::from(h.size) + HEADER_BYTES, limit);
                if h.row == 0 {
                    continue;
                }
                let shard = Shard {
                    sequence: header.sequence,
                    frame_id: h.frame_id,
                    generation: h.generation,
                    block: h.block,
                    blocks: h.blocks,
                    row: h.row,
                    data: h.data,
                    parity: h.parity,
                    size: h.size,
                    flags: header.flags,
                };
                let raw = &datagram[HEADER_BYTES..];
                let bytes = if header.channel == DATA_CHANNEL {
                    let len = usize::from(u16::from_be_bytes([raw[0], raw[1]]));
                    &raw[2..2 + len]
                } else {
                    raw
                };
                let result = receiver.push(shard, bytes);
                repaired += result.recovered;
                for frame in result.frames.into_iter().flatten() {
                    let mut output = vec![0; frame.access_unit_bytes()];
                    frame.copy_to(&mut output);
                    assert_eq!(output, expected);
                    assert_eq!(frame.id(), i as u32 + 1);
                    delivered += 1;
                }
            }
            assert_eq!((delivered, repaired), (1, 1));
        }
    }

    #[test]
    fn balances_multiblock_frames() {
        let mut sender = VideoPacketizer::new(1, 1, 1, 512).unwrap();
        let frame = vec![1; 256 * 510 + 1];
        let mut packets = sender.packetize(frame, false).unwrap();
        assert_eq!(packets.len(), 257);
        let last_of_first = packets.nth(128).unwrap();
        assert_eq!(last_of_first[20..28], [0, 0, 0, 2, 0, 128, 0, 129]);
        let first_of_last = packets.next().unwrap();
        assert_eq!(first_of_last[20..28], [0, 1, 0, 2, 0, 0, 0, 128]);
        let last = packets.last().unwrap();
        assert_eq!(last[1], END_OF_FRAME);
        assert_eq!(last[40..43], [0, 1, 1]);
    }
}
