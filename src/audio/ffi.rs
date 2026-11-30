//! Borrow Opus packet views only during the platform's synchronous decode callback.
use super::{Outcome, Playout, Receiver, Shard, Status};
use std::{ffi::c_void, ptr, slice};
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
            5 => Err(Status::Codec),
            6 => Err(Status::Rejected),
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
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_new(maximum: usize) -> *mut c_void {
    Receiver::new(maximum).map_or(ptr::null_mut(), crate::native::owned)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_free(raw: *mut c_void) {
    if !raw.is_null() {
        unsafe { drop(Box::from_raw(raw.cast::<Receiver>())) };
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_reset(raw: *mut c_void) {
    if let Some(receiver) = unsafe { raw.cast::<Receiver>().as_mut() } {
        receiver.reset();
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_push(
    raw: *mut c_void,
    shard: *const Shard,
    payload: *const u8,
    len: usize,
    callback: Option<Callback>,
    user: *mut c_void,
) -> Outcome {
    let (Some(receiver), Some(shard), Some(callback)) = (
        unsafe { raw.cast::<Receiver>().as_mut() },
        unsafe { shard.as_ref() },
        callback,
    ) else {
        return Outcome::new(Status::Invalid);
    };
    if payload.is_null() || len > 1152 {
        return Outcome::new(Status::Protocol);
    }
    receiver.push(
        *shard,
        unsafe { slice::from_raw_parts(payload, len) },
        &mut Decoder { callback, user },
    )
}
#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_audio_expire(
    raw: *mut c_void,
    sample: u64,
    callback: Option<Callback>,
    user: *mut c_void,
) -> Outcome {
    let (Some(receiver), Some(callback)) = (unsafe { raw.cast::<Receiver>().as_mut() }, callback)
    else {
        return Outcome::new(Status::Invalid);
    };
    receiver.expire(sample, &mut Decoder { callback, user })
}
