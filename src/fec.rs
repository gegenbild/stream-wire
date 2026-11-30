//! Systematic Cauchy Reed-Solomon parity over GF(256), primitive polynomial 0x11d.
const fn tables() -> ([u8; 256], [u8; 510]) {
    let mut log = [0; 256];
    let mut exp = [0; 510];
    let mut x = 1u8;
    let mut i = 0;
    while i < 255 {
        log[x as usize] = i as u8;
        exp[i] = x;
        exp[i + 255] = x;
        x = (x << 1) ^ if x & 0x80 != 0 { 0x1d } else { 0 };
        i += 1;
    }
    (log, exp)
}

const TABLES: ([u8; 256], [u8; 510]) = tables();

fn multiply(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    TABLES.1[usize::from(TABLES.0[a as usize]) + usize::from(TABLES.0[b as usize])]
}

fn inverse(x: u8) -> u8 {
    debug_assert_ne!(x, 0);
    TABLES.1[255 - usize::from(TABLES.0[x as usize])]
}

fn coefficient(parity_count: usize, row: usize, column: usize) -> u8 {
    inverse(((parity_count + column) ^ row) as u8)
}

pub(crate) fn fill_coefficients(weights: &mut [u8], data: usize, parity: usize) {
    for (row, entries) in weights.chunks_exact_mut(data).enumerate() {
        for (col, weight) in entries.iter_mut().enumerate() {
            *weight = coefficient(parity, row, col);
        }
    }
}

fn add_scaled(out: &mut [u8], source: &[u8], scale: u8) {
    if scale == 0 {
        return;
    }
    if scale == 1 {
        for (dst, src) in out.iter_mut().zip(source) {
            *dst ^= src;
        }
    } else {
        let base = usize::from(TABLES.0[scale as usize]);
        for (dst, &src) in out.iter_mut().zip(source) {
            if src != 0 {
                *dst ^= TABLES.1[base + usize::from(TABLES.0[src as usize])];
            }
        }
    }
}

/// Accumulate one systematic shard into a parity row, using the negotiated block dimensions.
pub fn add_parity_row(
    out: &mut [u8],
    data: &[u8],
    parity_count: usize,
    parity_index: usize,
    data_index: usize,
) {
    assert!(parity_index < parity_count && parity_count <= 255 && data_index < 255 - parity_count);
    assert_eq!(out.len(), data.len());
    add_scaled(
        out,
        data,
        coefficient(parity_count, parity_index, data_index),
    );
}

/// Invert a square matrix over GF(256). Each row operation is also applied to the identity.
fn invert(matrix: &mut [u8], inverse_matrix: &mut [u8], size: usize) -> bool {
    inverse_matrix.fill(0);
    for i in 0..size {
        inverse_matrix[i * size + i] = 1;
    }
    for col in 0..size {
        let Some(pivot) = (col..size).find(|&row| matrix[row * size + col] != 0) else {
            return false;
        };
        for a in [&mut *matrix, &mut *inverse_matrix] {
            for i in 0..size {
                a.swap(col * size + i, pivot * size + i);
            }
        }
        let scale = inverse(matrix[col * size + col]);
        for a in [&mut *matrix, &mut *inverse_matrix] {
            for value in &mut a[col * size..(col + 1) * size] {
                *value = multiply(*value, scale);
            }
        }
        for row in 0..size {
            if row == col {
                continue;
            }
            let scale = matrix[row * size + col];
            if scale == 0 {
                continue;
            }
            for a in [&mut *matrix, &mut *inverse_matrix] {
                for i in 0..size {
                    a[row * size + i] ^= multiply(scale, a[col * size + i]);
                }
            }
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairError {
    InvalidBlock,
    InsufficientShards,
    WorkspaceTooSmall,
}

/// Recover missing systematic rows with caller-owned scratch (two m-by-m matrices
/// plus two index arrays for m missing data shards). Missing parity rows may be empty.
pub fn reconstruct(
    data_count: usize,
    coefficients: &[u8],
    rows: &mut [&mut [u8]],
    missing: &[u8],
    workspace: &mut [u8],
) -> Result<(), RepairError> {
    if data_count == 0
        || data_count > rows.len()
        || rows.len() > 255
        || coefficients.len() != data_count * (rows.len() - data_count)
        || rows.len() != missing.len()
        || missing.iter().any(|&m| m > 1)
    {
        return Err(RepairError::InvalidBlock);
    }
    let size = rows[0].len();
    if size == 0
        || rows
            .iter()
            .enumerate()
            .any(|(i, r)| (i < data_count || missing[i] == 0) && r.len() != size)
    {
        return Err(RepairError::InvalidBlock);
    }
    let count = missing[..data_count].iter().filter(|&&v| v == 1).count();
    if count == 0 {
        return Ok(());
    }
    if missing[data_count..].iter().filter(|&&v| v == 0).count() < count {
        return Err(RepairError::InsufficientShards);
    }
    let needed = 2 * count + 2 * count * count;
    let workspace = workspace
        .get_mut(..needed)
        .ok_or(RepairError::WorkspaceTooSmall)?;
    let (absent, rest) = workspace.split_at_mut(count);
    let (parity, matrices) = rest.split_at_mut(count);
    let (matrix, inv) = matrices.split_at_mut(count * count);
    for (out, i) in absent
        .iter_mut()
        .zip((0..data_count).filter(|&i| missing[i] != 0))
    {
        *out = i as u8;
    }
    for (out, i) in parity
        .iter_mut()
        .zip((data_count..rows.len()).filter(|&i| missing[i] == 0))
    {
        *out = (i - data_count) as u8;
    }
    let weight = |r: u8, c: usize| coefficients[usize::from(r) * data_count + c];
    for (row, &r) in parity.iter().enumerate() {
        for (col, &c) in absent.iter().enumerate() {
            matrix[row * count + col] = weight(r, c.into());
        }
    }
    if !invert(matrix, inv, count) {
        return Err(RepairError::InvalidBlock);
    }
    for (index, &destination) in absent.iter().enumerate() {
        let destination = usize::from(destination);
        let (before, rest) = rows.split_at_mut(destination);
        let (dst, after) = rest.split_first_mut().unwrap();
        dst.fill(0);
        let weights = &inv[index * count..(index + 1) * count];
        for (&r, &weight) in parity.iter().zip(weights) {
            add_scaled(
                dst,
                after[data_count + usize::from(r) - destination - 1],
                weight,
            );
        }
        for (column, &mark) in missing[..data_count].iter().enumerate() {
            if mark != 0 {
                continue;
            }
            let weight = parity
                .iter()
                .zip(weights)
                .fold(0, |sum, (&r, &w)| sum ^ multiply(w, weight(r, column)));
            let source: &[u8] = if column < destination {
                before[column]
            } else {
                after[column - destination - 1]
            };
            add_scaled(dst, source, weight);
        }
    }
    Ok(())
}

#[cfg(feature = "c-api")]
mod ffi;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_two_row_erasures_restore_the_original_audio_block() {
        let mut original = [[0u8; 32]; 6];
        let (data, parity) = original.split_at_mut(4);
        let mut coefficients = Vec::new();
        for (i, row) in data.iter_mut().enumerate() {
            for (j, byte) in row.iter_mut().enumerate() {
                *byte = (113 * i + 29 * j) as u8;
            }
        }
        for (r, output) in parity.iter_mut().enumerate() {
            for (i, row) in data.iter().enumerate() {
                coefficients.push(coefficient(2, r, i));
                add_parity_row(output, row, 2, r, i);
            }
        }
        for a in 0..6 {
            for b in a + 1..6 {
                let mut received = original;
                let mut marks = [0; 6];
                for i in [a, b] {
                    received[i].fill(0);
                    marks[i] = 1;
                }
                let mut rows = received.each_mut().map(|row| &mut row[..]);
                reconstruct(4, &coefficients, &mut rows, &marks, &mut [0; 12]).unwrap();
                assert_eq!(&received[..4], &original[..4]);
            }
        }
    }

    #[test]
    fn canonical_audio_parity_coefficients() {
        for (j, row) in [[0x8e, 0xf4, 0x47, 0xa7], [0xf4, 0x8e, 0xa7, 0x47]]
            .iter()
            .enumerate()
        {
            for (i, coefficient) in row.iter().enumerate() {
                let mut out = [0xa5; 2];
                add_parity_row(&mut out, &[0, 1], 2, j, i);
                assert_eq!(out, [0xa5, 0xa5 ^ coefficient]);
            }
        }
    }
}
