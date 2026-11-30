//! The protocol C wrapper validates row counts, shard lengths, pointers and disjoint storage.
use super::{add_scaled, coefficient, reconstruct};
use std::slice::{from_raw_parts, from_raw_parts_mut};

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_rs_coefficients(out: *mut u8, data: u16, parity: u16) {
    let (d, p) = (usize::from(data), usize::from(parity));
    let coefficients = unsafe { from_raw_parts_mut(out, d * p) };
    for (row, weights) in coefficients.chunks_exact_mut(d).enumerate() {
        for (col, weight) in weights.iter_mut().enumerate() {
            *weight = coefficient(p, row, col);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_rs_encode(
    coefficients: *const u8,
    data: u16,
    parity: u16,
    size: usize,
    sources: *const *const u8,
    outputs: *const *mut u8,
) {
    let (d, p) = (usize::from(data), usize::from(parity));
    let weights = unsafe { from_raw_parts(coefficients, d * p) };
    let sources = unsafe { from_raw_parts(sources, d) };
    let outputs = unsafe { from_raw_parts(outputs, p) };
    for (&output, weights) in outputs.iter().zip(weights.chunks_exact(d)) {
        let dst = unsafe { from_raw_parts_mut(output, size) };
        dst.fill(0);
        for (&src, &weight) in sources.iter().zip(weights) {
            let row = unsafe { from_raw_parts(src, size) };
            add_scaled(dst, row, weight);
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn stream_wire_rs_reconstruct(
    coefficients: *const u8,
    data: u16,
    parity: u16,
    size: usize,
    pointers: *const *mut u8,
    missing: *const u8,
    workspace: *mut u8,
    workspace_size: usize,
) -> i32 {
    let (d, p) = (usize::from(data), usize::from(parity));
    // The checked C entry invokes this hook only when at least one data row is missing.
    let pointers = unsafe { from_raw_parts(pointers, d + p) };
    let missing = unsafe { from_raw_parts(missing, d + p) };
    let weights = unsafe { from_raw_parts(coefficients, d * p) };
    let work = unsafe { from_raw_parts_mut(workspace, workspace_size) };
    let mut rows: [&mut [u8]; 255] = std::array::from_fn(|_| &mut [][..]);
    for (i, &pointer) in pointers.iter().enumerate() {
        if i < d || missing[i] == 0 {
            rows[i] = unsafe { from_raw_parts_mut(pointer, size) };
        }
    }
    if reconstruct(d, weights, &mut rows[..d + p], missing, work).is_ok() {
        0
    } else {
        -1
    }
}
