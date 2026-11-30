//! Ordered reassembly of at most two video frames. The native adapter validates
//! the transport context and canonical DATAGRAM before supplying a shard.
use super::{END_OF_FRAME, KEY_FRAME, START_OF_FRAME};
use crate::{
    fec,
    sequence::{Admission, Window},
};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Shard {
    pub sequence: u32,
    pub frame_id: u32,
    pub generation: u32,
    pub block: u16,
    pub blocks: u16,
    pub row: u16,
    pub data: u16,
    pub parity: u16,
    pub size: u16,
    pub flags: u8,
}

impl Shard {
    fn parity(self) -> bool {
        self.row >= self.data
    }
    fn key(self) -> bool {
        self.flags & KEY_FRAME != 0
    }
    fn valid(self, payload: &[u8]) -> bool {
        let final_data = u32::from(self.block) + 1 == u32::from(self.blocks)
            && u32::from(self.row) + 1 == u32::from(self.data);
        let start = self.block == 0 && self.row == 0;
        self.frame_id != 0
            && self.frame_id <= i32::MAX as u32
            && (1..=64).contains(&self.blocks)
            && self.block < self.blocks
            && self.data != 0
            && usize::from(self.data) + usize::from(self.parity) <= 255
            && usize::from(self.row) < usize::from(self.data) + usize::from(self.parity)
            && (512..=65_488).contains(&self.size)
            && self.size.is_multiple_of(16)
            && self.flags & !(KEY_FRAME | START_OF_FRAME | END_OF_FRAME) == 0
            && if self.parity() {
                self.flags & (START_OF_FRAME | END_OF_FRAME) == 0
                    && payload.len() == usize::from(self.size)
            } else {
                !payload.is_empty()
                    && payload.len() <= usize::from(self.size) - 2
                    && (final_data || payload.len() == usize::from(self.size) - 2)
                    && (self.flags & START_OF_FRAME != 0) == start
                    && (self.flags & END_OF_FRAME != 0) == final_data
            }
    }
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Accepted = 0,
    Dropped = 1,
    Ready = 2,
    RequestIdr = 3,
    Protocol = 4,
    Resource = 5,
}
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Window = 1,
    Conflict = 2,
    InvalidAccessUnit = 3,
    MissingKey = 4,
}

#[derive(Default)]
struct Bytes(Vec<u8>);
impl Drop for Bytes {
    fn drop(&mut self) {
        #[cfg(feature = "c-api")]
        for b in &mut self.0 {
            // Preserve the native receiver's explicit erase before recycling frame storage.
            unsafe {
                std::ptr::write_volatile(b, 0);
            }
        }
        #[cfg(not(feature = "c-api"))]
        {
            self.0.fill(0);
            std::hint::black_box(&mut self.0);
        }
    }
}
impl Bytes {
    fn copy(data: &[u8]) -> Result<Self, Status> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(data.len())
            .map_err(|_| Status::Resource)?;
        bytes.extend_from_slice(data);
        Ok(Self(bytes))
    }
}

fn initialized<T: Default>(n: usize) -> Result<Vec<T>, Status> {
    let mut out = Vec::new();
    out.try_reserve_exact(n).map_err(|_| Status::Resource)?;
    out.resize_with(n, T::default);
    Ok(out)
}

#[derive(Default)]
struct Block {
    rows: Vec<Bytes>,
    data: usize,
    present_data: usize,
    present_parity: usize,
}

impl Block {
    fn recover(
        &mut self,
        size: usize,
        last: bool,
        remaining: usize,
    ) -> Result<(usize, usize), Status> {
        let missing_count = self.data - self.present_data;
        let parities = self.rows.len() - self.data;
        let mut marks = [0u8; 255];
        let mut systematic = initialized::<u8>(self.data * size)?;
        for (i, (dst, source)) in systematic
            .chunks_exact_mut(size)
            .zip(&self.rows[..self.data])
            .enumerate()
        {
            let bytes = &source.0;
            if bytes.is_empty() {
                marks[i] = 1;
            } else {
                dst[..2].copy_from_slice(&(bytes.len() as u16).to_be_bytes());
                dst[2..2 + bytes.len()].copy_from_slice(bytes);
            }
        }
        let mut coefficients = initialized(self.data * parities)?;
        fec::fill_coefficients(&mut coefficients, self.data, parities);
        let mut work = initialized(2 * missing_count * (missing_count + 1))?;
        let mut refs: [&mut [u8]; 255] = std::array::from_fn(|_| &mut [][..]);
        let n = self.rows.len();
        for (i, buf) in systematic.chunks_exact_mut(size).enumerate() {
            refs[i] = buf;
        }
        for (i, row) in self.rows[self.data..].iter_mut().enumerate() {
            if row.0.is_empty() {
                marks[self.data + i] = 1;
            } else {
                refs[self.data + i] = &mut row.0;
            }
        }
        fec::reconstruct(
            self.data,
            &coefficients,
            &mut refs[..n],
            &marks[..n],
            &mut work,
        )
        .map_err(|_| Status::Protocol)?;
        let mut bytes_recovered = 0;
        for (i, raw) in systematic.chunks_exact(size).enumerate() {
            if marks[i] == 0 {
                continue;
            }
            let len = u16::from_be_bytes([raw[0], raw[1]]) as usize;
            if len == 0
                || len > size - 2
                || (!(last && i + 1 == self.data) && len != size - 2)
                || bytes_recovered + len > remaining
                || raw[2 + len..].iter().any(|&v| v != 0)
            {
                return Err(Status::Protocol);
            }
            self.rows[i] = Bytes::copy(&raw[2..2 + len])?;
            bytes_recovered += len;
        }
        self.present_data = self.data;
        Ok((missing_count, bytes_recovered))
    }
}

pub struct Frame {
    id: u32,
    key: bool,
    size: usize,
    blocks: Vec<Block>,
    bytes: usize,
    parity_bytes: usize,
}
impl Frame {
    fn new(shard: Shard) -> Result<Self, Status> {
        Ok(Self {
            id: shard.frame_id,
            key: shard.key(),
            size: shard.size.into(),
            blocks: initialized(shard.blocks.into())?,
            bytes: 0,
            parity_bytes: 0,
        })
    }
    fn complete(&self) -> bool {
        self.blocks
            .iter()
            .all(|b| b.data != 0 && b.data == b.present_data)
    }
    pub fn id(&self) -> u32 {
        self.id
    }
    pub fn is_key(&self) -> bool {
        self.key
    }
    pub fn access_unit_bytes(&self) -> usize {
        self.bytes
    }
    fn annex_b(&self) -> bool {
        let head = &self.blocks[0].rows[0].0;
        head.len() >= 4 && (head.starts_with(&[0, 0, 1]) || head.starts_with(&[0, 0, 0, 1]))
    }
    pub fn copy_to(&self, output: &mut [u8]) {
        assert_eq!(output.len(), self.bytes);
        let mut offset = 0;
        for block in &self.blocks {
            for row in &block.rows[..block.data] {
                output[offset..offset + row.0.len()].copy_from_slice(&row.0);
                offset += row.0.len();
            }
        }
    }
    fn payload(&self, shard: Shard) -> Option<&[u8]> {
        let row = self
            .blocks
            .get(usize::from(shard.block))?
            .rows
            .get(usize::from(shard.row))?;
        (!row.0.is_empty()).then_some(row.0.as_slice())
    }
    fn insert(&mut self, shard: Shard, payload: &[u8], limit: usize) -> Result<usize, Status> {
        let nblocks = self.blocks.len();
        if nblocks != usize::from(shard.blocks)
            || self.size != usize::from(shard.size)
            || self.key != shard.key()
        {
            return Err(Status::RequestIdr);
        }
        let last = usize::from(shard.block) + 1 == nblocks;
        let block = &mut self.blocks[usize::from(shard.block)];
        let data = usize::from(shard.data);
        let total = data + usize::from(shard.parity);
        if block.rows.is_empty() {
            block.rows = initialized(total)?;
            block.data = data;
        } else if block.data != data || block.rows.len() != total {
            return Err(Status::RequestIdr);
        }
        let slot = &mut block.rows[usize::from(shard.row)];
        if !slot.0.is_empty() {
            return if slot.0 == payload {
                Ok(0)
            } else {
                Err(Status::RequestIdr)
            };
        }
        if shard.parity() {
            if self.parity_bytes + payload.len() > limit + nblocks * self.size {
                return Err(Status::Protocol);
            }
            block.present_parity += 1;
            self.parity_bytes += payload.len();
        } else {
            if self.bytes + payload.len() > limit {
                return Err(Status::Protocol);
            }
            block.present_data += 1;
            self.bytes += payload.len();
        }
        *slot = Bytes::copy(payload)?;
        if block.present_data < data && block.present_data + block.present_parity >= data {
            if (data - 1) * (self.size - 2) + 1 > limit {
                return Err(Status::Protocol);
            }
            let (n, bytes) = block.recover(self.size, last, limit - self.bytes)?;
            self.bytes += bytes;
            return Ok(n);
        }
        Ok(0)
    }
}

pub struct Output {
    pub status: Status,
    pub reason: Reason,
    pub recovered: usize,
    pub frames: [Option<Frame>; 2],
}
impl Output {
    fn status(status: Status) -> Self {
        Self {
            status,
            reason: Reason::Window,
            recovered: 0,
            frames: [None, None],
        }
    }
}

/// Two in-flight ordered frames and independent sequence spaces for systematic and parity shards.
pub struct Receiver {
    limit: usize,
    generation: u32,
    max_parity: u8,
    frames: Vec<Frame>,
    sequences: [Window<Shard>; 2],
    highest: u32,
    retired: u32,
    awaiting: bool,
    notified: bool,
}
impl Receiver {
    pub fn new(limit: usize, generation: u32, max_parity: u8) -> Result<Self, Status> {
        if !(64 * 1024..=32 * 1024 * 1024).contains(&limit) || generation == 0 || max_parity > 40 {
            return Err(Status::Protocol);
        }
        let mut frames = Vec::new();
        frames.try_reserve_exact(2).map_err(|_| Status::Resource)?;
        Ok(Self {
            limit,
            generation,
            max_parity,
            frames,
            sequences: std::array::from_fn(|_| Window::default()),
            highest: 0,
            retired: 0,
            awaiting: true,
            notified: false,
        })
    }
    pub fn reset(&mut self) {
        self.frames.clear();
        self.awaiting = true;
        self.notified = false;
    }
    fn retire_window(&mut self) {
        if let Some(last) = self.frames.last() {
            self.retired = self.retired.max(last.id);
        }
        self.frames.clear();
    }
    fn recovery(&mut self, reason: Reason, discard: bool) -> Output {
        if discard {
            if self.awaiting && self.frames.first().is_some_and(|f| f.key) {
                self.notified = false;
            }
            self.retire_window();
        }
        self.awaiting = true;
        if self.notified {
            return Output::status(Status::Dropped);
        }
        self.notified = true;
        let mut out = Output::status(Status::RequestIdr);
        out.reason = reason;
        out
    }
    pub fn push(&mut self, shard: Shard, payload: &[u8]) -> Output {
        if !shard.valid(payload)
            || shard.generation != self.generation
            || usize::from(shard.parity)
                > (usize::from(shard.data) * usize::from(self.max_parity)).div_ceil(100)
        {
            return Output::status(Status::Protocol);
        }
        match self.sequences[usize::from(shard.parity())].admit(shard.sequence, shard) {
            Admission::Expired => return Output::status(Status::Dropped),
            Admission::Duplicate(previous) => {
                if let Some(frame) = self.frames.iter().find(|f| f.id == shard.frame_id)
                    && (previous != shard || frame.payload(shard) != Some(payload))
                {
                    return self.recovery(Reason::Conflict, true);
                }
                return Output::status(Status::Dropped);
            }
            Admission::Fresh => {}
        }
        if self.highest == i32::MAX as u32 && shard.frame_id == 1 {
            return Output::status(Status::Protocol);
        }
        self.highest = self.highest.max(shard.frame_id);
        if shard.frame_id <= self.retired {
            return Output::status(Status::Dropped);
        }
        let index = match self.frames.binary_search_by_key(&shard.frame_id, |f| f.id) {
            Ok(i) => i,
            Err(mut i) => {
                if shard.key() && i == self.frames.len() {
                    self.retire_window();
                    i = 0;
                } else if self.awaiting
                    && !self
                        .frames
                        .first()
                        .is_some_and(|f| f.key && shard.frame_id > f.id)
                {
                    return self.recovery(Reason::MissingKey, false);
                }
                if self.frames.len() == 2 {
                    return self.recovery(Reason::Window, true);
                }
                let frame = match Frame::new(shard) {
                    Ok(f) => f,
                    Err(e) => return Output::status(e),
                };
                self.frames.insert(i, frame);
                i
            }
        };
        let repaired = match self.frames[index].insert(shard, payload, self.limit) {
            Ok(n) => n,
            Err(Status::RequestIdr) => return self.recovery(Reason::Conflict, true),
            Err(status) => {
                self.retire_window();
                return Output::status(status);
            }
        };
        let mut out = Output::status(Status::Accepted);
        out.recovered = repaired;
        for slot in &mut out.frames {
            if !self.frames.first().is_some_and(Frame::complete) {
                break;
            }
            if !self.frames[0].annex_b() {
                return self.recovery(Reason::InvalidAccessUnit, true);
            }
            let frame = self.frames.remove(0);
            self.retired = self.retired.max(frame.id);
            if frame.key {
                self.awaiting = false;
                self.notified = false;
            }
            *slot = Some(frame);
            out.status = Status::Ready;
        }
        out
    }
}
