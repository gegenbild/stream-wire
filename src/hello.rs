//! The complete stream-0 prefix allowed in a Streaming Early Hello.
//! Callers delimit the record and establish its QUIC protection level separately.

use crate::reliable::{Envelope, Lane};

pub const CONTROL_PREFACE: &[u8; Lane::SIZE] = &Lane {
    kind: 0x10,
    wire_id: 0,
}
.encode();
pub const STREAMING_MINOR: u16 = 2;
pub const CAPABILITY_MASK: u64 = 0x1fff;
const HELLO_ID: u64 = 2;
const SOFTWARE_VERSION_MAX: usize = 64;
const TLV_HEADER: usize = 8;
const FIXED_PAYLOAD: usize = 3 * TLV_HEADER + 2 + 8;
const PREFIX_LEN: usize = Lane::SIZE + Envelope::SIZE;

/// Maximum cumulative bytes an admission reader needs to retain for this record.
pub const MAX_EARLY_HELLO: usize = PREFIX_LEN + FIXED_PAYLOAD + SOFTWARE_VERSION_MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelloError {
    InvalidFraming,
    InvalidPayload,
    UnsupportedField,
    IncompatibleVersion,
}

/// Unauthenticated peer declarations. The caller negotiates capabilities after admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientHello<'a> {
    pub minor: u16,
    pub capabilities: u64,
    pub software_version: &'a str,
}

impl ClientHello<'_> {
    fn validate(&self) -> Result<(), HelloError> {
        if self.minor != STREAMING_MINOR || self.capabilities & !CAPABILITY_MASK != 0 {
            return Err(HelloError::IncompatibleVersion);
        }
        let version = self.software_version.as_bytes();
        if !(1..=SOFTWARE_VERSION_MAX).contains(&version.len()) || version.contains(&0) {
            return Err(HelloError::InvalidPayload);
        }
        Ok(())
    }

    /// Encode the Control preface and the correlation-2 request, in wire order.
    pub fn encode_early_hello(&self) -> Result<Vec<u8>, HelloError> {
        self.validate()?;
        let payload_len = FIXED_PAYLOAD + self.software_version.len();
        let mut out = Vec::with_capacity(PREFIX_LEN + payload_len);
        out.extend_from_slice(CONTROL_PREFACE);
        out.extend_from_slice(
            &Envelope {
                kind: 1,
                flags: 0,
                payload_len: payload_len as u32,
                status: 0,
                correlation: HELLO_ID,
            }
            .encode(),
        );
        for (id, value) in [
            (1u16, self.minor.to_be_bytes().as_slice()),
            (2, self.capabilities.to_be_bytes().as_slice()),
            (3, self.software_version.as_bytes()),
        ] {
            push_scalar(&mut out, id, value);
        }
        Ok(out)
    }
}

/// Decode one complete Early Hello, borrowing the version string from the input.
pub fn decode_early_hello(bytes: &[u8]) -> Result<ClientHello<'_>, HelloError> {
    let request = bytes
        .strip_prefix(CONTROL_PREFACE)
        .ok_or(HelloError::InvalidFraming)?;
    decode_hello_request(request)
}

/// Decode the request envelope and its payload after consuming the lane preface.
pub fn decode_hello_request(request: &[u8]) -> Result<ClientHello<'_>, HelloError> {
    let envelope = Envelope::decode(request).ok_or(HelloError::InvalidFraming)?;
    let mut payload = &request[Envelope::SIZE..];
    if payload.len() > MAX_EARLY_HELLO - PREFIX_LEN
        || envelope.kind != 1
        || envelope.flags != 0
        || envelope.payload_len as usize != payload.len()
        || envelope.status != 0
        || envelope.correlation != HELLO_ID
    {
        return Err(HelloError::InvalidFraming);
    }
    let minor: [u8; 2] = read_scalar(&mut payload, 1)?
        .try_into()
        .map_err(|_| HelloError::InvalidPayload)?;
    let caps: [u8; 8] = read_scalar(&mut payload, 2)?
        .try_into()
        .map_err(|_| HelloError::InvalidPayload)?;
    let version = read_scalar(&mut payload, 3)?;
    if !payload.is_empty() {
        // Read its header before classifying an unknown or duplicate trailing field.
        read_field(&mut payload)?;
        return Err(HelloError::InvalidPayload);
    }
    let hello = ClientHello {
        minor: u16::from_be_bytes(minor),
        capabilities: u64::from_be_bytes(caps),
        software_version: std::str::from_utf8(version).map_err(|_| HelloError::InvalidPayload)?,
    };
    hello.validate()?;
    Ok(hello)
}

fn read_scalar<'a>(bytes: &mut &'a [u8], expected_id: u16) -> Result<&'a [u8], HelloError> {
    let (id, value) = read_field(bytes)?;
    if id != expected_id {
        return Err(HelloError::InvalidPayload);
    }
    Ok(value)
}

fn read_field<'a>(bytes: &mut &'a [u8]) -> Result<(u16, &'a [u8]), HelloError> {
    let header = bytes
        .split_off(..TLV_HEADER)
        .ok_or(HelloError::InvalidPayload)?;
    let id = u16::from_be_bytes([header[0], header[1]]);
    let len = u32::from_be_bytes(header[4..8].try_into().unwrap()) as usize;
    let value = bytes.split_off(..len).ok_or(HelloError::InvalidPayload)?;
    if !(1..=3).contains(&id) || header[2..4] != [0; 2] {
        return Err(HelloError::UnsupportedField);
    }
    Ok((id, value))
}

/// Listener-wide values returned by the v1 Streaming Hello.
pub struct HostHello {
    pub capabilities: u64,
    pub host_id: [u8; 16],
    pub max_control_payload: u32,
    pub max_bulk_payload: u32,
}

impl HostHello {
    /// Encode the two successful responses for proof-first or replayed 1-RTT admission.
    pub fn encode_cold_success(&self) -> Result<Vec<u8>, HelloError> {
        if self.capabilities & !CAPABILITY_MASK != 0
            || !(1..=65536).contains(&self.max_control_payload)
            || !(1..=16777216).contains(&self.max_bulk_payload)
        {
            return Err(HelloError::InvalidPayload);
        }
        let mut out = Vec::with_capacity(122);
        for (kind, id, length) in [(4u16, 1u64, 0u32), (1, HELLO_ID, 74)] {
            out.extend_from_slice(
                &Envelope {
                    kind,
                    flags: 1,
                    payload_len: length,
                    status: 0,
                    correlation: id,
                }
                .encode(),
            );
        }
        for (id, value) in [
            (1u16, STREAMING_MINOR.to_be_bytes().as_slice()),
            (2, self.capabilities.to_be_bytes().as_slice()),
            (3, self.host_id.as_slice()),
            (4, self.max_control_payload.to_be_bytes().as_slice()),
            (5, self.max_bulk_payload.to_be_bytes().as_slice()),
        ] {
            push_scalar(&mut out, id, value);
        }
        Ok(out)
    }
}

fn push_scalar(out: &mut Vec<u8>, id: u16, value: &[u8]) {
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&(value.len() as u32).to_be_bytes());
    out.extend_from_slice(value);
}
