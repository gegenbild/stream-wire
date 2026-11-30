//! Network byte order for the 24-byte video and 20-byte audio shard headers.
//! The C entry points use the host-order public moonlight protocol struct layouts.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VideoHeader {
    pub frame_id: u32,
    pub block: u16,
    pub blocks: u16,
    pub row: u16,
    pub data: u16,
    pub parity: u16,
    pub size: u16,
    pub generation: u32,
}

impl VideoHeader {
    pub const LEN: usize = 24;

    pub fn encode(self) -> [u8; Self::LEN] {
        let mut out = [0; Self::LEN];
        out[..4].copy_from_slice(&self.frame_id.to_be_bytes());
        for (dest, field) in out[4..16].as_chunks_mut::<2>().0.iter_mut().zip([
            self.block,
            self.blocks,
            self.row,
            self.data,
            self.parity,
            self.size,
        ]) {
            *dest = field.to_be_bytes();
        }
        out[16..20].copy_from_slice(&self.generation.to_be_bytes());
        out
    }

    pub fn decode(input: &[u8]) -> Option<Self> {
        let h = input.first_chunk::<{ Self::LEN }>()?;
        if h[20..] != [0; 4] {
            return None;
        }
        let word = |i: usize| u16::from_be_bytes([h[i], h[i + 1]]);
        Some(Self {
            frame_id: u32::from_be_bytes(h[..4].try_into().unwrap()),
            block: word(4),
            blocks: word(6),
            row: word(8),
            data: word(10),
            parity: word(12),
            size: word(14),
            generation: u32::from_be_bytes(h[16..20].try_into().unwrap()),
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AudioHeader {
    pub block: u32,
    pub row: u16,
    pub size: u16,
    pub sample: u64,
}

impl AudioHeader {
    pub const LEN: usize = 20;

    pub fn encode(self) -> [u8; Self::LEN] {
        let mut out = [0; Self::LEN];
        out[..4].copy_from_slice(&self.block.to_be_bytes());
        out[4..6].copy_from_slice(&self.row.to_be_bytes());
        out[6..10].copy_from_slice(&[0, 4, 0, 2]);
        out[10..12].copy_from_slice(&self.size.to_be_bytes());
        out[12..20].copy_from_slice(&self.sample.to_be_bytes());
        out
    }

    pub fn decode(input: &[u8]) -> Option<Self> {
        let h = input.first_chunk::<{ Self::LEN }>()?;
        if h[6..10] != [0, 4, 0, 2] {
            return None;
        }
        Some(Self {
            block: u32::from_be_bytes(h[..4].try_into().unwrap()),
            row: u16::from_be_bytes(h[4..6].try_into().unwrap()),
            size: u16::from_be_bytes(h[10..12].try_into().unwrap()),
            sample: u64::from_be_bytes(h[12..20].try_into().unwrap()),
        })
    }
}

pub(crate) fn systematic_payload(coding: &[u8], maximum: usize) -> Option<&[u8]> {
    let len = usize::from(u16::from_be_bytes(*coding.first_chunk::<2>()?));
    if len == 0 || len > maximum {
        return None;
    }
    let (packet, padding) = coding[2..].split_at_checked(len)?;
    padding.iter().all(|&byte| byte == 0).then_some(packet)
}

#[cfg(feature = "c-api")]
mod ffi {
    use super::*;
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_video_header_decode(
        input: *const [u8; VideoHeader::LEN],
        out: *mut VideoHeader,
    ) -> bool {
        match VideoHeader::decode(unsafe { &*input }) {
            Some(header) => {
                unsafe { out.write(header) };
                true
            }
            None => false,
        }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_audio_header_decode(
        input: *const [u8; AudioHeader::LEN],
        out: *mut AudioHeader,
    ) -> bool {
        match AudioHeader::decode(unsafe { &*input }) {
            Some(header) => {
                unsafe { out.write(header) };
                true
            }
            None => false,
        }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_video_header_encode(
        header: *const VideoHeader,
        output: *mut [u8; VideoHeader::LEN],
    ) {
        unsafe { output.write((*header).encode()) }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_audio_header_encode(
        header: *const AudioHeader,
        output: *mut [u8; AudioHeader::LEN],
    ) {
        unsafe { output.write((*header).encode()) }
    }
}
