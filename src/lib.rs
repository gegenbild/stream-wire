//! The common 16-byte streaming DATAGRAM envelope. Channel semantics and
//! session authorization are checked by the caller after structural decoding.
#![cfg_attr(not(feature = "c-api"), forbid(unsafe_code))]

pub mod audio;
pub mod fec;
pub mod hello;
pub mod input;
pub mod media;
#[cfg(feature = "c-api")]
mod native;
mod sequence;
pub mod shard;
pub mod video;

pub mod reliable;

pub const HEADER_LEN: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct DatagramHeader {
    pub channel: u8,
    pub flags: u8,
    pub session_wire_id: u32,
    pub media_epoch: u32,
    pub sequence: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    ReservedBits,
}

impl DatagramHeader {
    pub fn encode(self) -> [u8; HEADER_LEN] {
        let mut out = [0; HEADER_LEN];
        out[0] = self.channel;
        out[1] = self.flags;
        out[4..8].copy_from_slice(&self.session_wire_id.to_be_bytes());
        out[8..12].copy_from_slice(&self.media_epoch.to_be_bytes());
        out[12..16].copy_from_slice(&self.sequence.to_be_bytes());
        out
    }

    pub fn decode(packet: &[u8]) -> Result<Self, DecodeError> {
        let h = packet
            .first_chunk::<HEADER_LEN>()
            .ok_or(DecodeError::Truncated)?;
        if h[2] != 0 || h[3] != 0 {
            return Err(DecodeError::ReservedBits);
        }
        Ok(Self {
            channel: h[0],
            flags: h[1],
            session_wire_id: u32::from_be_bytes([h[4], h[5], h[6], h[7]]),
            media_epoch: u32::from_be_bytes([h[8], h[9], h[10], h[11]]),
            sequence: u32::from_be_bytes([h[12], h[13], h[14], h[15]]),
        })
    }
}

/// Decode an envelope for the native client. Output is written only on success.
///
/// # Safety
/// A non-null input of length at least 16 must be readable for 16 bytes.
/// A non-null output must be aligned and writable for one DatagramHeader.
#[cfg(feature = "c-api")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stream_wire_decode_header(
    input: *const u8,
    len: usize,
    out: *mut DatagramHeader,
) -> i32 {
    if input.is_null() || out.is_null() {
        return -1;
    }
    if len < HEADER_LEN {
        return 1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(input, HEADER_LEN) };
    match DatagramHeader::decode(bytes) {
        Ok(header) => {
            unsafe { out.write(header) };
            0
        }
        Err(DecodeError::Truncated) => 1,
        Err(DecodeError::ReservedBits) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "c-api")]
    #[test]
    fn native_media_discriminants_match_c_headers() {
        use audio::Status as Audio;
        use video::receive::{Reason, Status as Video};

        let audio = include_str!("../include/stream_wire_audio.h");
        let video = include_str!("../include/stream_wire_video.h");
        for (header, prefix, variants) in [
            (
                audio,
                "STREAM_WIRE_AUDIO_",
                &[
                    ("INVALID", Audio::Invalid as u32),
                    ("ACCEPTED", Audio::Accepted as u32),
                    ("DROPPED", Audio::Dropped as u32),
                    ("PUBLISHED", Audio::Published as u32),
                    ("PROTOCOL", Audio::Protocol as u32),
                    ("CODEC", Audio::Codec as u32),
                    ("REJECTED", Audio::Rejected as u32),
                    ("RESOURCE", Audio::Resource as u32),
                ][..],
            ),
            (
                video,
                "STREAM_WIRE_VIDEO_",
                &[
                    ("ACCEPTED", Video::Accepted as u32),
                    ("DROPPED", Video::Dropped as u32),
                    ("READY", Video::Ready as u32),
                    ("REQUEST_IDR", Video::RequestIdr as u32),
                    ("PROTOCOL", Video::Protocol as u32),
                    ("RESOURCE", Video::Resource as u32),
                    ("WINDOW", Reason::Window as u32),
                    ("CONFLICT", Reason::Conflict as u32),
                    ("INVALID_ACCESS_UNIT", Reason::InvalidAccessUnit as u32),
                    ("MISSING_KEY", Reason::MissingKey as u32),
                ][..],
            ),
        ] {
            for (name, value) in variants {
                let declaration = format!("{prefix}{name} = {value},");
                assert!(
                    header.lines().any(|line| line.trim() == declaration),
                    "Missing C discriminant: {declaration}",
                );
            }
        }
    }

    #[cfg(feature = "c-api")]
    #[test]
    fn native_decoder_writes_only_complete_valid_envelopes() {
        let expected = DatagramHeader {
            channel: 3,
            flags: 0,
            session_wire_id: 73,
            media_epoch: 0,
            sequence: 19,
        };
        let sentinel = DatagramHeader {
            channel: 0,
            ..expected
        };
        let mut out = sentinel;
        let mut wire = expected.encode();
        unsafe {
            assert_eq!(stream_wire_decode_header(wire.as_ptr(), 15, &mut out), 1);
            assert_eq!(
                stream_wire_decode_header(std::ptr::null(), 16, &mut out),
                -1
            );
            wire[2] = 1;
            assert_eq!(stream_wire_decode_header(wire.as_ptr(), 16, &mut out), 2);
            assert_eq!(out, sentinel);
            wire[2] = 0;
            assert_eq!(stream_wire_decode_header(wire.as_ptr(), 16, &mut out), 0);
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn established_envelope_layout_and_reserved_field() {
        let h = DatagramHeader {
            channel: 2,
            flags: 1,
            session_wire_id: 0x10203040,
            media_epoch: 4,
            sequence: u32::MAX,
        };
        let mut wire = [
            2, 1, 0, 0, 0x10, 0x20, 0x30, 0x40, 0, 0, 0, 4, 255, 255, 255, 255,
        ];
        assert_eq!(h.encode(), wire);
        assert_eq!(DatagramHeader::decode(&wire), Ok(h));
        assert_eq!(
            DatagramHeader::decode(&wire[..15]),
            Err(DecodeError::Truncated)
        );
        wire[3] = 1;
        assert_eq!(
            DatagramHeader::decode(&wire),
            Err(DecodeError::ReservedBits)
        );
    }
}
