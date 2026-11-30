//! Native ownership and direct writes into the Android adapter's AU storage.
use super::receive::{Reason, Receiver, Status};
use crate::media::{self, DecodedPacket, VideoLimits};
use std::{ffi::c_void, ptr, slice};

#[repr(C)]
struct Outcome {
    status: i32,
    recovery_reason: u32,
    repaired: usize,
}

struct Video {
    limits: VideoLimits,
    receiver: Receiver,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_new(
    wire: u32,
    epoch: u32,
    datagram: u16,
    shard: u16,
    max_au: usize,
    generation: u32,
    max_fec: u8,
) -> *mut c_void {
    let Some(limits) = VideoLimits::new(wire, epoch, datagram, shard, max_fec != 0) else {
        return ptr::null_mut();
    };
    let Ok(receiver) = Receiver::new(max_au, generation, max_fec) else {
        return ptr::null_mut();
    };
    crate::native::owned(Video { limits, receiver })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_reset(raw: *mut c_void) {
    if let Some(receiver) = unsafe { raw.cast::<Video>().as_mut() } {
        receiver.receiver.reset();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_free(raw: *mut c_void) {
    if !raw.is_null() {
        unsafe { drop(Box::from_raw(raw.cast::<Video>())) };
    }
}

type OutputFn = unsafe extern "C" fn(*mut c_void, u32, u8, usize) -> *mut u8;

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_push_packet(
    raw: *mut c_void,
    packet: *const DecodedPacket,
    output: Option<OutputFn>,
    user: *mut c_void,
) -> Outcome {
    let mut result = Outcome {
        status: Status::Protocol as i32,
        recovery_reason: Reason::Window as u32,
        repaired: 0,
    };
    let (Some(video), Some(output)) = (unsafe { raw.cast::<Video>().as_mut() }, output) else {
        return result;
    };
    let packet = unsafe { media::from_decoded(packet) };
    let (shard, coding) = match packet.and_then(|p| video.limits.shard(p)) {
        Ok(Some(parts)) => parts,
        Ok(None) => {
            result.status = Status::Dropped as i32;
            return result;
        }
        Err(_) => return result,
    };
    let receiver = &mut video.receiver;
    let outcome = receiver.push(shard, coding);
    result.status = outcome.status as i32;
    result.recovery_reason = outcome.reason as u32;
    result.repaired = outcome.recovered;
    for frame in outcome.frames.into_iter().flatten() {
        let storage = unsafe {
            output(
                user,
                frame.id(),
                frame.is_key().into(),
                frame.access_unit_bytes(),
            )
        };
        if storage.is_null() {
            receiver.reset();
            result.status = Status::Resource as i32;
            break;
        }
        frame.copy_to(unsafe { slice::from_raw_parts_mut(storage, frame.access_unit_bytes()) });
    }
    result
}
