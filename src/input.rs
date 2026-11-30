//! Typed protocol-v1 input records and channel-5 motion datagrams. Stream
//! framing, session permissions and ordering between motion and edges belong
//! to the connection consuming these records.
use crate::{DatagramHeader, HEADER_LEN, reliable::Envelope};

pub const MOTION_CHANNEL: u8 = 5;
const MOTION_PREFIX_LEN: usize = HEADER_LEN + 8;
const TOUCH_MOTION_LEN: usize = 16;
pub const MAX_MOTION_DATAGRAM: usize = MOTION_PREFIX_LEN + TOUCH_MOTION_LEN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Key {
        page: u16,
        usage: u16,
        pressed: bool,
        modifiers: u8,
    },
    Button {
        x: u16,
        y: u16,
        button: u8,
        pressed: bool,
    },
    Scroll {
        at: Option<(u16, u16)>,
        vertical: i16,
        horizontal: i16,
    },
    Touch {
        contact: u32,
        phase: TouchEdge,
        sample: TouchSample,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchEdge {
    Down,
    Up,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchSample {
    pub x: u16,
    pub y: u16,
    pub pressure: u16,
    pub major: u16,
    pub minor: u16,
    pub rotation_centidegrees: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Pointer { x: u16, y: u16 },
    Touch { contact: u32, sample: TouchSample },
}

// Offsets below are used only after checking the exact subtype body length.
fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes(b[i..i + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}

impl TouchSample {
    fn decode(b: &[u8]) -> Self {
        Self {
            x: u16_at(b, 0),
            y: u16_at(b, 2),
            pressure: u16_at(b, 4),
            major: u16_at(b, 6),
            minor: u16_at(b, 8),
            rotation_centidegrees: u16_at(b, 10) as i16,
        }
    }
}

/// Length of the reliable payload after its 24-byte SQM1 notification header.
pub fn reliable_payload_size(header: &[u8]) -> Option<usize> {
    let h = Envelope::decode(header)?;
    (h.kind == 0x400
        && h.flags == 4
        && h.status == 0
        && h.correlation == 0
        && (30..=48).contains(&h.payload_len))
    .then_some(h.payload_len as usize)
}

pub fn decode_reliable(frame: &[u8]) -> Option<(u32, Edge)> {
    let n = reliable_payload_size(frame)?;
    let p = frame.get(Envelope::SIZE..)?;
    if p.len() != n
        || p[..8] != [0, 1, 0, 0, 0, 0, 0, 4]
        || p[12..20] != [0, 2, 0, 0, 0, 0, 0, 2]
        || p[22..26] != [0, 3, 0, 0]
        || u32_at(p, 26) as usize != n - 30
    {
        return None;
    }
    let seq = u32_at(p, 8);
    if seq == 0 {
        return None;
    }
    let b = &p[30..];
    let e = match (u16_at(p, 20), b.len()) {
        (0x101, 8) => {
            let page = u16_at(b, 0);
            let usage = u16_at(b, 2);
            let pressed = b[4] == 1;
            let modifiers = b[5];
            if page == 0
                || usage == 0
                || b[4] > 1
                || b[6..] != [0, 0]
                || (page == 7
                    && (0xe0..=0xe7).contains(&usage)
                    && (modifiers & (1 << (usage - 0xe0)) != 0) != pressed)
            {
                return None;
            }
            Edge::Key {
                page,
                usage,
                pressed,
                modifiers,
            }
        }
        (0x104, 18) if b[5] == 0 => {
            let phase = match b[4] {
                1 => TouchEdge::Down,
                2 => TouchEdge::Up,
                3 if b[6..] == [0; 12] => TouchEdge::Cancel,
                _ => return None,
            };
            Edge::Touch {
                contact: u32_at(b, 0),
                phase,
                sample: TouchSample::decode(&b[6..]),
            }
        }
        (0x106, 6) if (1..=5).contains(&b[4]) && b[5] <= 1 => Edge::Button {
            x: u16_at(b, 0),
            y: u16_at(b, 2),
            button: b[4],
            pressed: b[5] == 1,
        },
        (0x105, 4) | (0x107, 8) => {
            let i = b.len() - 4;
            let vertical = u16_at(b, i) as i16;
            let horizontal = u16_at(b, i + 2) as i16;
            if vertical == 0 && horizontal == 0 {
                return None;
            }
            Edge::Scroll {
                at: (i > 0).then(|| (u16_at(b, 0), u16_at(b, 2))),
                vertical,
                horizontal,
            }
        }
        _ => return None,
    };
    Some((seq, e))
}

pub fn decode_motion(wire: u32, bytes: &[u8]) -> Option<(u32, Motion)> {
    let header = DatagramHeader::decode(bytes).ok()?;
    let body = bytes.get(MOTION_PREFIX_LEN..)?;
    if wire == 0
        || header.session_wire_id != wire
        || header.channel != MOTION_CHANNEL
        || header.flags != 0
        || header.media_epoch != 0
        || header.sequence == 0
        || header.sequence != u32_at(bytes, 16)
        || usize::from(u16_at(bytes, 22)) != body.len()
    {
        return None;
    }
    let event = match (u16_at(bytes, 20), body.len()) {
        (2, 4) => Motion::Pointer {
            x: u16_at(body, 0),
            y: u16_at(body, 2),
        },
        (3, TOUCH_MOTION_LEN) => Motion::Touch {
            contact: u32_at(body, 0),
            sample: TouchSample::decode(&body[4..]),
        },
        _ => return None,
    };
    Some((header.sequence, event))
}

#[cfg(feature = "c-api")]
mod ffi {
    use super::*;
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_validate_reliable_input(data: *const u8, len: usize) -> bool {
        if data.is_null() || !(58..=72).contains(&len) {
            return false;
        }
        decode_reliable(unsafe { std::slice::from_raw_parts(data, len) }).is_some()
    }
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stream_wire_validate_realtime_input(
        wire: u32,
        data: *const u8,
        len: usize,
    ) -> bool {
        if data.is_null() || (len != MOTION_PREFIX_LEN + 4 && len != MAX_MOTION_DATAGRAM) {
            return false;
        }
        decode_motion(wire, unsafe { std::slice::from_raw_parts(data, len) }).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(payload: &[u8]) -> Vec<u8> {
        let mut frame = Envelope {
            kind: 0x400,
            flags: 4,
            payload_len: payload.len() as u32,
            status: 0,
            correlation: 0,
        }
        .encode()
        .to_vec();
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn canonical_edges_and_motion_preserve_contact_shape_and_modifiers() {
        let expected = TouchSample {
            x: 0x1122,
            y: 0x3344,
            pressure: 0x5566,
            major: 0x7788,
            minor: 0x99aa,
            rotation_centidegrees: -1234,
        };
        let contact = 0xa1b2c3d4;
        let sequence = 0x01020304;
        let edge = envelope(&[
            0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x01, 0x02, 0x03, 0x04, 0x00, 0x02,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x01, 0x04, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x12, 0xa1, 0xb2, 0xc3, 0xd4, 0x01, 0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66,
            0x77, 0x88, 0x99, 0xaa, 0xfb, 0x2e,
        ]);
        assert_eq!(
            decode_reliable(&edge),
            Some((
                sequence,
                Edge::Touch {
                    contact,
                    phase: TouchEdge::Down,
                    sample: expected
                }
            ))
        );
        let motion = [
            0x05, 0x00, 0x00, 0x00, 0x11, 0x22, 0x33, 0x44, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02,
            0x03, 0x04, 0x01, 0x02, 0x03, 0x04, 0x00, 0x03, 0x00, 0x10, 0xa1, 0xb2, 0xc3, 0xd4,
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xfb, 0x2e,
        ];
        assert_eq!(
            decode_motion(0x11223344, &motion),
            Some((
                sequence,
                Motion::Touch {
                    contact,
                    sample: expected
                }
            ))
        );
        assert_eq!(decode_motion(0, &motion), None);
        assert_eq!(decode_motion(0x11223345, &motion), None);
        let key = envelope(&[
            0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x01, 0x02, 0x03, 0x04, 0x00, 0x02,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x01, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x08, 0x00, 0x07, 0x00, 0x04, 0x01, 0x03, 0x00, 0x00,
        ]);
        assert_eq!(
            decode_reliable(&key),
            Some((
                sequence,
                Edge::Key {
                    page: 7,
                    usage: 4,
                    pressed: true,
                    modifiers: 3
                }
            ))
        );
    }
}
