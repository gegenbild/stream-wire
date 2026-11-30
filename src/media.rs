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

pub const MICROPHONE_CHANNEL: u8 = 8;
pub const MAX_MICROPHONE_PAYLOAD: usize = 1500;
pub const MAX_MICROPHONE_DATAGRAM: usize = HEADER_LEN + MAX_MICROPHONE_PAYLOAD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaError {
    Malformed,
}

#[derive(Clone, Copy)]
enum Channel {
    Video { parity: bool },
    Audio { parity: bool },
}

pub struct Packet<'a> {
    header: DatagramHeader,
    channel: Channel,
    payload: &'a [u8],
}

impl<'a> Packet<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, MediaError> {
        let header = DatagramHeader::decode(bytes).map_err(|_| MediaError::Malformed)?;
        let channel = match header.channel {
            1 | 2
                if header.media_epoch != 0
                    && header.flags & !0x0f == 0
                    && header.flags & (KEY_FRAME | REFERENCE_RECOVERY)
                        != KEY_FRAME | REFERENCE_RECOVERY =>
            {
                Channel::Video {
                    parity: header.channel == 2,
                }
            }
            3 | 4 if header.media_epoch == 0 && header.flags == 0 => Channel::Audio {
                parity: header.channel == 4,
            },
            _ => return Err(MediaError::Malformed),
        };
        if header.session_wire_id == 0 {
            return Err(MediaError::Malformed);
        }
        Ok(Self {
            header,
            channel,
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
        let Channel::Video { parity } = packet.channel else {
            return Err(MediaError::Malformed);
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
        let Channel::Audio { parity } = packet.channel else {
            return Err(MediaError::Malformed);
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
pub(crate) unsafe fn from_raw<'a>(ptr: *const u8, len: usize) -> Result<Packet<'a>, MediaError> {
    if ptr.is_null() || len > usize::from(u16::MAX) {
        return Err(MediaError::Malformed);
    }
    Packet::decode(unsafe { std::slice::from_raw_parts(ptr, len) })
}

#[cfg(feature = "c-api")]
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_media_header(
    ptr: *const u8,
    len: usize,
    out: *mut DatagramHeader,
) -> bool {
    let (Ok(packet), Some(out)) = (unsafe { from_raw(ptr, len) }, unsafe { out.as_mut() }) else {
        return false;
    };
    *out = packet.header;
    true
}
