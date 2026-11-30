//! Native ownership and direct writes into the Android adapter's AU storage.
use super::receive::{Reason, Receiver, Shard, Status};
use std::{ffi::c_void, ptr, slice};

#[repr(C)]
struct Outcome {
    status: i32,
    recovery_reason: u32,
    repaired: usize,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_new(
    max_au: usize,
    generation: u32,
    max_fec: u8,
) -> *mut c_void {
    let Ok(value) = Receiver::new(max_au, generation, max_fec) else {
        return ptr::null_mut();
    };
    crate::native::owned(value)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_reset(raw: *mut c_void) {
    if let Some(receiver) = unsafe { raw.cast::<Receiver>().as_mut() } {
        receiver.reset();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_free(raw: *mut c_void) {
    if !raw.is_null() {
        unsafe { drop(Box::from_raw(raw.cast::<Receiver>())) };
    }
}

type OutputFn = unsafe extern "C" fn(*mut c_void, u32, u8, usize) -> *mut u8;

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_video_push(
    raw: *mut c_void,
    shard: *const Shard,
    payload: *const u8,
    size: usize,
    output: Option<OutputFn>,
    user: *mut c_void,
) -> Outcome {
    let mut result = Outcome {
        status: Status::Protocol as i32,
        recovery_reason: Reason::Window as u32,
        repaired: 0,
    };
    let (Some(receiver), Some(shard), Some(output)) = (
        unsafe { raw.cast::<Receiver>().as_mut() },
        unsafe { shard.as_ref() },
        output,
    ) else {
        return result;
    };
    if payload.is_null() || size == 0 || size > 65_488 {
        return result;
    }
    let input = unsafe { slice::from_raw_parts(payload, size) };
    let outcome = receiver.push(*shard, input);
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
