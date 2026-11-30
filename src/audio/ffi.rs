//! Borrow Opus packet views only during the platform's synchronous decode callback.
use super::{Outcome, Playout, Receiver, Status};
use crate::media::{self, AudioLimits, DecodedPacket};
use std::{ffi::c_void, ptr};
#[repr(C)]
struct Packet {
    data: *const u8,
    len: usize,
}
type Callback = unsafe extern "C" fn(*mut c_void, u64, *const Packet, u8) -> i32;
struct Decoder {
    callback: Callback,
    user: *mut c_void,
}
impl Decoder {
    fn dispatch(&self, sample: u64, packets: *const Packet, recovered: u8) -> Result<(), Status> {
        match unsafe { (self.callback)(self.user, sample, packets, recovered) } {
            0 => Ok(()),
            status if status == Status::Codec as i32 => Err(Status::Codec),
            status if status == Status::Rejected as i32 => Err(Status::Rejected),
            _ => Err(Status::Resource),
        }
    }
}
impl Playout for Decoder {
    fn emit(
        &mut self,
        sample: u64,
        packets: [Option<&[u8]>; 4],
        recovered: u8,
    ) -> Result<(), Status> {
        let views = packets.map(|p| match p {
            Some(p) => Packet {
                data: p.as_ptr(),
                len: p.len(),
            },
            None => Packet {
                data: ptr::null(),
                len: 0,
            },
        });
        self.dispatch(sample, views.as_ptr(), recovered)
    }
    fn reset_decoder(&mut self) -> Result<(), Status> {
        self.dispatch(0, ptr::null(), 0)
    }
}
struct Audio {
    limits: AudioLimits,
    receiver: Receiver,
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_new(wire: u32, datagram: u16, maximum: u16) -> *mut c_void {
    let Some(limits) = AudioLimits::new(wire, datagram, maximum) else {
        return ptr::null_mut();
    };
    let Some(receiver) = Receiver::new(usize::from(maximum)) else {
        return ptr::null_mut();
    };
    crate::native::owned(Audio { limits, receiver })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_free(raw: *mut c_void) {
    if !raw.is_null() {
        unsafe { drop(Box::from_raw(raw.cast::<Audio>())) };
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_reset(raw: *mut c_void) {
    if let Some(receiver) = unsafe { raw.cast::<Audio>().as_mut() } {
        receiver.receiver.reset();
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_push_packet(
    raw: *mut c_void,
    packet: *const DecodedPacket,
    callback: Option<Callback>,
    user: *mut c_void,
) -> Outcome {
    let (Some(audio), Some(callback)) = (unsafe { raw.cast::<Audio>().as_mut() }, callback) else {
        return Outcome::new(Status::Invalid);
    };
    let packet = unsafe { media::from_decoded(packet) };
    match packet.and_then(|p| audio.limits.shard(p)) {
        Ok(Some((shard, coding))) => {
            audio
                .receiver
                .push(shard, coding, &mut Decoder { callback, user })
        }
        Ok(None) => Outcome::new(Status::Dropped),
        Err(_) => Outcome::new(Status::Protocol),
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_expire(
    raw: *mut c_void,
    sample: u64,
    callback: Option<Callback>,
    user: *mut c_void,
) -> Outcome {
    let (Some(receiver), Some(callback)) = (unsafe { raw.cast::<Audio>().as_mut() }, callback)
    else {
        return Outcome::new(Status::Invalid);
    };
    receiver
        .receiver
        .expire(sample, &mut Decoder { callback, user })
}
