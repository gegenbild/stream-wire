//! Fixed network-order headers shared by streaming control and reliable input.
//! Message limits, allowed kinds, and session binding are enforced by the caller.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub kind: u8,
    pub wire_id: u32,
}

impl Lane {
    pub const SIZE: usize = 16;

    pub const fn encode(self) -> [u8; Self::SIZE] {
        let [a, b, c, d] = self.wire_id.to_be_bytes();
        [
            b'S', b'S', b'Q', b'1', self.kind, 0, 0, 16, a, b, c, d, 0, 0, 0, 0,
        ]
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let data = data.first_chunk::<16>()?;
        if &data[..4] != b"SSQ1" || data[5..8] != [0, 0, 16] || data[12..] != [0; 4] {
            return None;
        }
        Some(Self {
            kind: data[4],
            wire_id: u32::from_be_bytes(data[8..12].try_into().ok()?),
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub kind: u16,
    pub flags: u16,
    pub payload_len: u32,
    pub status: u32,
    pub correlation: u64,
}

impl Envelope {
    pub const SIZE: usize = 24;

    pub fn encode(self) -> [u8; Self::SIZE] {
        let mut out = [0; Self::SIZE];
        out[..4].copy_from_slice(b"SQM1");
        out[4..6].copy_from_slice(&self.kind.to_be_bytes());
        out[6..8].copy_from_slice(&self.flags.to_be_bytes());
        out[8..12].copy_from_slice(&self.payload_len.to_be_bytes());
        out[12..16].copy_from_slice(&self.status.to_be_bytes());
        out[16..].copy_from_slice(&self.correlation.to_be_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let data = data.first_chunk::<24>()?;
        if &data[..4] != b"SQM1" {
            return None;
        }
        Some(Self {
            kind: u16::from_be_bytes(data[4..6].try_into().ok()?),
            flags: u16::from_be_bytes(data[6..8].try_into().ok()?),
            payload_len: u32::from_be_bytes(data[8..12].try_into().ok()?),
            status: u32::from_be_bytes(data[12..16].try_into().ok()?),
            correlation: u64::from_be_bytes(data[16..].try_into().ok()?),
        })
    }
}

// Internal ABI of the native codec. Its public entry points check null pointers,
// input/output sizes and protocol-specific validation before publishing results.
#[cfg(feature = "c-api")]
mod ffi {
    use super::*;
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_encode_lane(value: Lane, output: *mut [u8; Lane::SIZE]) {
        unsafe { output.write(value.encode()) }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_decode_lane(
        input: *const [u8; Lane::SIZE],
        out: *mut Lane,
    ) -> bool {
        if let Some(header) = Lane::decode(unsafe { &*input }) {
            unsafe { out.write(header) };
            true
        } else {
            false
        }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_encode_envelope(
        value: Envelope,
        output: *mut [u8; Envelope::SIZE],
    ) {
        unsafe { output.write(value.encode()) }
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_decode_envelope(
        input: *const [u8; Envelope::SIZE],
        out: *mut Envelope,
    ) -> bool {
        if let Some(header) = Envelope::decode(unsafe { &*input }) {
            unsafe { out.write(header) };
            true
        } else {
            false
        }
    }
}
