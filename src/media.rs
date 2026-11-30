//! Decode Host media DATAGRAMs before handing their shards to the receivers.
use crate::{
    DatagramHeader, HEADER_LEN, audio,
    shard::{AudioHeader, VideoHeader, systematic_payload},
    video::receive,
};

const REFERENCE_RECOVERY: u8 = 8;
const KEY_FRAME: u8 = 1;
const VIDEO_HEADERS: usize = HEADER_LEN + VideoHeader::LEN;
const AUDIO_HEADERS: usize = HEADER_LEN + AudioHeader::LEN;

const VIDEO_DATA_CHANNEL: u8 = 1;
const VIDEO_PARITY_CHANNEL: u8 = 2;
const AUDIO_DATA_CHANNEL: u8 = 3;
const AUDIO_PARITY_CHANNEL: u8 = 4;
pub const MICROPHONE_CHANNEL: u8 = 8;
pub const MAX_MICROPHONE_PAYLOAD: usize = 1500;
pub const MAX_MICROPHONE_DATAGRAM: usize = HEADER_LEN + MAX_MICROPHONE_PAYLOAD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaError {
    Malformed,
}

pub struct Packet<'a> {
    header: DatagramHeader,
    payload: &'a [u8],
}

impl<'a> Packet<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, MediaError> {
        let header = DatagramHeader::decode(bytes).map_err(|_| MediaError::Malformed)?;
        let valid_channel = match header.channel {
            VIDEO_DATA_CHANNEL | VIDEO_PARITY_CHANNEL => {
                header.media_epoch != 0
                    && header.flags & !0x0f == 0
                    && header.flags & (KEY_FRAME | REFERENCE_RECOVERY)
                        != KEY_FRAME | REFERENCE_RECOVERY
            }
            AUDIO_DATA_CHANNEL | AUDIO_PARITY_CHANNEL => {
                header.media_epoch == 0 && header.flags == 0
            }
            _ => false,
        };
        if !valid_channel || header.session_wire_id == 0 {
            return Err(MediaError::Malformed);
        }
        Ok(Self {
            header,
            payload: &bytes[HEADER_LEN..],
        })
    }
}

pub struct VideoLimits {
    wire: u32,
    epoch: u32,
    maximum_shard: u16,
    allow_parity: bool,
}

impl VideoLimits {
    pub fn new(
        wire: u32,
        epoch: u32,
        datagram: u16,
        maximum_shard: u16,
        allow_parity: bool,
    ) -> Option<Self> {
        (wire != 0
            && epoch != 0
            && (512..=65_488).contains(&maximum_shard)
            && maximum_shard.is_multiple_of(16)
            && usize::from(maximum_shard) + VIDEO_HEADERS <= usize::from(datagram))
        .then_some(Self {
            wire,
            epoch,
            maximum_shard,
            allow_parity,
        })
    }

    /// A valid packet for an older epoch is silently dropped. The reassembler
    /// checks frame boundaries, row counts, and the negotiated parity budget.
    pub fn shard<'a>(
        &self,
        packet: Packet<'a>,
    ) -> Result<Option<(receive::Shard, &'a [u8])>, MediaError> {
        let parity = match packet.header.channel {
            VIDEO_DATA_CHANNEL => false,
            VIDEO_PARITY_CHANNEL => true,
            _ => return Err(MediaError::Malformed),
        };
        let header = VideoHeader::decode(packet.payload).ok_or(MediaError::Malformed)?;
        let coding = &packet.payload[VideoHeader::LEN..];
        if coding.len() != usize::from(header.size) {
            return Err(MediaError::Malformed);
        }
        if packet.header.session_wire_id != self.wire || packet.header.media_epoch != self.epoch {
            return Ok(None);
        }
        if (parity && !self.allow_parity)
            || parity != (header.row >= header.data)
            || header.size > self.maximum_shard
            || packet.header.flags & REFERENCE_RECOVERY != 0
        {
            return Err(MediaError::Malformed);
        }
        let payload = if parity {
            coding
        } else {
            systematic_payload(coding, usize::from(header.size).saturating_sub(2))
                .ok_or(MediaError::Malformed)?
        };
        Ok(Some((
            receive::Shard {
                sequence: packet.header.sequence,
                frame_id: header.frame_id,
                generation: header.generation,
                block: header.block,
                blocks: header.blocks,
                row: header.row,
                data: header.data,
                parity: header.parity,
                size: header.size,
                flags: packet.header.flags,
            },
            payload,
        )))
    }
}

pub struct AudioLimits {
    wire: u32,
    datagram: usize,
}

impl AudioLimits {
    pub fn new(wire: u32, datagram: u16, maximum_packet: u16) -> Option<Self> {
        let datagram = usize::from(datagram);
        let capacity = datagram.checked_sub(AUDIO_HEADERS)? / 16 * 16;
        (wire != 0
            && capacity >= 16
            && (1..=1150).contains(&maximum_packet)
            && usize::from(maximum_packet) <= capacity - 2)
            .then_some(Self { wire, datagram })
    }

    /// The reassembler verifies Opus shard sizes and sample/block alignment.
    pub fn shard<'a>(
        &self,
        packet: Packet<'a>,
    ) -> Result<Option<(audio::Shard, &'a [u8])>, MediaError> {
        let parity = match packet.header.channel {
            AUDIO_DATA_CHANNEL => false,
            AUDIO_PARITY_CHANNEL => true,
            _ => return Err(MediaError::Malformed),
        };
        let header = AudioHeader::decode(packet.payload).ok_or(MediaError::Malformed)?;
        let coding = &packet.payload[AudioHeader::LEN..];
        if coding.len() != usize::from(header.size) {
            return Err(MediaError::Malformed);
        }
        if packet.header.session_wire_id != self.wire {
            return Ok(None);
        }
        if coding.len() + AUDIO_HEADERS > self.datagram || parity != (header.row >= 4) {
            return Err(MediaError::Malformed);
        }
        Ok(Some((
            audio::Shard {
                sample: header.sample,
                sequence: packet.header.sequence,
                block: header.block,
                row: header.row,
                size: header.size,
            },
            coding,
        )))
    }
}

#[cfg(feature = "c-api")]
#[repr(C)]
pub(crate) struct DecodedPacket {
    header: DatagramHeader,
    payload: *const u8,
    payload_len: usize,
}

/// Borrow a packet returned by `stream_wire_decode_media`.
///
/// # Safety
/// The packet view and its payload must remain readable for the returned borrow.
#[cfg(feature = "c-api")]
pub(crate) unsafe fn from_decoded<'a>(
    packet: *const DecodedPacket,
) -> Result<Packet<'a>, MediaError> {
    let packet = unsafe { packet.as_ref() }.ok_or(MediaError::Malformed)?;
    if packet.payload.is_null() || packet.payload_len > usize::from(u16::MAX) - HEADER_LEN {
        return Err(MediaError::Malformed);
    }
    Ok(Packet {
        header: packet.header,
        payload: unsafe { std::slice::from_raw_parts(packet.payload, packet.payload_len) },
    })
}

#[cfg(feature = "c-api")]
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_decode_media(
    ptr: *const u8,
    len: usize,
    out: *mut DecodedPacket,
) -> bool {
    if ptr.is_null() || len > usize::from(u16::MAX) || out.is_null() {
        return false;
    }
    let Ok(packet) = Packet::decode(unsafe { std::slice::from_raw_parts(ptr, len) }) else {
        return false;
    };
    unsafe {
        out.write(DecodedPacket {
            header: packet.header,
            payload: packet.payload.as_ptr(),
            payload_len: packet.payload.len(),
        })
    };
    true
}

#[cfg(all(test, feature = "c-api"))]
mod tests {
    use super::*;

    #[test]
    fn native_media_decoder_borrows_payload_only_after_envelope_validation() {
        let mut view = DecodedPacket {
            header: DatagramHeader {
                channel: 0,
                flags: 0,
                session_wire_id: 0,
                media_epoch: 0,
                sequence: 0,
            },
            payload: std::ptr::null(),
            payload_len: 0,
        };
        let header = DatagramHeader {
            channel: VIDEO_DATA_CHANNEL,
            flags: KEY_FRAME,
            session_wire_id: 17,
            media_epoch: 5,
            sequence: 19,
        };
        let mut bytes = [0; HEADER_LEN + 3];
        bytes[..HEADER_LEN].copy_from_slice(&header.encode());
        bytes[HEADER_LEN..].copy_from_slice(&[2, 3, 5]);

        let decode = |bytes: &[u8], view| unsafe {
            stream_wire_decode_media(bytes.as_ptr(), bytes.len(), view)
        };
        assert!(!decode(&bytes[..HEADER_LEN - 1], &mut view));
        bytes[1] |= REFERENCE_RECOVERY;
        assert!(!decode(&bytes, &mut view));
        assert!(view.payload.is_null());
        assert_eq!(view.header.session_wire_id, 0);

        bytes[1] = KEY_FRAME;
        assert!(decode(&bytes, &mut view));
        assert_eq!(view.header, header);
        assert_eq!(view.payload, bytes[HEADER_LEN..].as_ptr());
        assert_eq!(unsafe { from_decoded(&view).unwrap() }.payload, &[2, 3, 5]);
    }
}
