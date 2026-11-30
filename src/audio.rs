//! Fixed 4+2 Opus shard reassembly on a 48 kHz sample timeline.
//! Playout callbacks receive four 5 ms Opus packets (None requests decoder PLC).
use crate::{
    fec,
    sequence::{Admission, Window},
};

#[cfg(feature = "c-api")]
mod ffi;

const SAMPLES: u64 = 960;
const MAX_SIZE: usize = 1152;
const ROWS: usize = 6;
const LIMIT: usize = 2;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shard {
    pub sample: u64,
    pub sequence: u32,
    pub block: u32,
    pub row: u16,
    pub size: u16,
}

#[repr(i32)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Invalid,
    Accepted,
    Dropped,
    Published,
    Protocol,
    Codec,
    Rejected,
    Resource,
}

#[repr(C)]
pub struct Outcome {
    pub status: Status,
    pub emitted: usize,
    pub repaired: usize,
    pub concealed: usize,
    pub decoder_reset: u8,
}

impl Outcome {
    fn new(status: Status) -> Self {
        Self {
            status,
            emitted: 0,
            repaired: 0,
            concealed: 0,
            decoder_reset: 0,
        }
    }
}

pub type Packets<'a> = [Option<&'a [u8]>; 4];

pub trait Playout {
    fn emit(&mut self, sample: u64, packets: Packets<'_>, recovered: u8) -> Result<(), Status>;
    fn reset_decoder(&mut self) -> Result<(), Status>;
}

#[derive(Default)]
struct Slot {
    sample: Option<u64>,
    id: u32,
    size: usize,
    present: u8,
    invalid: bool,
    rows: Rows,
}
struct Rows([[u8; MAX_SIZE]; ROWS]);
impl Default for Rows {
    fn default() -> Self {
        Self([[0; MAX_SIZE]; ROWS])
    }
}

fn packet(raw: &[u8], maximum: usize) -> Option<&[u8]> {
    let len = usize::from(u16::from_be_bytes([raw[0], raw[1]]));
    (len != 0 && len <= maximum && len + 2 <= raw.len() && raw[2 + len..].iter().all(|&x| x == 0))
        .then(|| &raw[2..2 + len])
}

impl Slot {
    fn ready(&self) -> bool {
        self.invalid || self.present.count_ones() >= 4
    }
    fn packets(&mut self, max: usize) -> Result<(Packets<'_>, u8), Status> {
        let mut repaired = 0;
        if self.invalid || self.sample.is_none() {
            return Ok(([None; 4], 0));
        }
        let marks: [u8; ROWS] = std::array::from_fn(|i| u8::from(self.present & (1 << i) == 0));
        let complete = self.present.count_ones() >= 4;
        if complete {
            repaired = marks[..4].iter().sum();
            if repaired > 0 {
                let mut refs = self.rows.0.each_mut().map(|r| &mut r[..self.size]);
                fec::reconstruct(
                    4,
                    &[0x8e, 0xf4, 0x47, 0xa7, 0xf4, 0x8e, 0xa7, 0x47],
                    &mut refs,
                    &marks,
                    &mut [0; 12],
                )
                .map_err(|_| Status::Codec)?;
            }
        }
        let mut packets = [None; 4];
        for (i, out) in packets.iter_mut().enumerate() {
            if complete || marks[i] == 0 {
                let Some(bytes) = packet(&self.rows.0[i][..self.size], max) else {
                    return Ok(([None; 4], 0));
                };
                *out = Some(bytes);
            }
        }
        Ok((packets, repaired))
    }
}

pub struct Receiver {
    maximum: usize,
    next: u64,
    slots: [Slot; LIMIT],
    sequences: [Window<Shard>; 2],
}

impl Receiver {
    pub fn new(maximum: usize) -> Option<Self> {
        (1..=1150).contains(&maximum).then(|| Self {
            maximum,
            next: 0,
            slots: std::array::from_fn(|_| Slot::default()),
            sequences: std::array::from_fn(|_| Window::default()),
        })
    }
    pub fn reset(&mut self) {
        self.next = 0;
        self.slots = std::array::from_fn(|_| Slot::default());
        self.sequences = std::array::from_fn(|_| Window::default());
    }
    fn slot(&self, sample: u64) -> Option<usize> {
        self.slots.iter().position(|s| s.sample == Some(sample))
    }
    fn bounded(sample: u64) -> bool {
        sample.is_multiple_of(SAMPLES) && sample <= u64::MAX - SAMPLES
    }
    fn emit(&mut self, out: &mut Outcome, sink: &mut impl Playout) -> Result<(), Status> {
        let index = self.slot(self.next);
        let (packets, recovered) = if let Some(i) = index {
            self.slots[i].packets(self.maximum)?
        } else {
            ([None; 4], 0)
        };
        let concealed = packets.iter().filter(|r| r.is_none()).count();
        sink.emit(self.next, packets, recovered)?;
        out.status = Status::Published;
        out.emitted += 1;
        out.repaired += usize::from(recovered);
        out.concealed += concealed;
        if let Some(i) = index {
            self.slots[i] = Slot::default();
        }
        self.next += SAMPLES;
        Ok(())
    }
    fn drain(&mut self, out: &mut Outcome, sink: &mut impl Playout) -> Result<(), Status> {
        while self.slot(self.next).is_some_and(|i| self.slots[i].ready()) {
            self.emit(out, sink)?;
        }
        Ok(())
    }
    // At most two forced blocks are decoded/concealed before reanchoring the decoder.
    fn advance(
        &mut self,
        end: u64,
        resume: u64,
        out: &mut Outcome,
        sink: &mut impl Playout,
    ) -> Result<(), Status> {
        let mut count = 0;
        while self.next <= end {
            if count == LIMIT {
                sink.reset_decoder()?;
                self.next = resume;
                self.slots = std::array::from_fn(|_| Slot::default());
                out.decoder_reset = 1;
                break;
            }
            self.emit(out, sink)?;
            count += 1;
        }
        Ok(())
    }
    pub fn expire(&mut self, sample: u64, sink: &mut impl Playout) -> Outcome {
        let mut out = Outcome::new(Status::Dropped);
        if !Self::bounded(sample) {
            out.status = Status::Invalid;
            return out;
        }
        if let Err(status) = self.advance(sample, sample + SAMPLES, &mut out, sink) {
            out.status = status;
            self.reset();
        }
        out
    }
    fn accept(
        &mut self,
        shard: Shard,
        payload: &[u8],
        out: &mut Outcome,
        sink: &mut impl Playout,
    ) -> Result<(), Status> {
        if !Self::bounded(shard.sample)
            || shard.block != (shard.sample / SAMPLES) as u32
            || usize::from(shard.row) >= ROWS
            || !(16..=MAX_SIZE).contains(&payload.len())
            || payload.len() != usize::from(shard.size)
            || !payload.len().is_multiple_of(16)
            || (shard.row < 4 && packet(payload, self.maximum).is_none())
        {
            return Err(Status::Protocol);
        }
        if shard.sample < self.next {
            out.status = Status::Dropped;
            return Ok(());
        }
        let row = usize::from(shard.row);
        match self.sequences[usize::from(row >= 4)].admit(shard.sequence, shard) {
            Admission::Expired => {
                out.status = Status::Dropped;
                return Ok(());
            }
            Admission::Duplicate(old) => {
                if old.sample != shard.sample || old.block != shard.block || old.row != shard.row {
                    return Err(Status::Protocol);
                }
                let Some(i) = self.slot(shard.sample) else {
                    out.status = Status::Dropped;
                    return Ok(());
                };
                let slot = &mut self.slots[i];
                if old.size == shard.size && slot.rows.0[row][..slot.size] == *payload {
                    out.status = Status::Dropped;
                    return Ok(());
                }
                slot.invalid = true;
                return self.drain(out, sink);
            }
            Admission::Fresh => {}
        }
        let index = if let Some(i) = self.slot(shard.sample) {
            i
        } else {
            if let Some(last_expired) = shard.sample.checked_sub(LIMIT as u64 * SAMPLES) {
                self.advance(last_expired, shard.sample, out, sink)?;
            }
            let i = self
                .slots
                .iter()
                .position(|s| s.sample.is_none())
                .ok_or(Status::Resource)?;
            self.slots[i].sample = Some(shard.sample);
            self.slots[i].size = payload.len();
            self.slots[i].id = shard.block;
            i
        };
        let slot = &mut self.slots[index];
        if slot.size != payload.len() || slot.id != shard.block || slot.present & (1 << row) != 0 {
            slot.invalid = true;
        }
        if !slot.invalid {
            slot.rows.0[row][..payload.len()].copy_from_slice(payload);
            slot.present |= 1 << row;
        }
        self.drain(out, sink)
    }
    pub fn push(&mut self, shard: Shard, payload: &[u8], sink: &mut impl Playout) -> Outcome {
        let mut out = Outcome::new(Status::Accepted);
        if let Err(status) = self.accept(shard, payload, &mut out, sink) {
            out.status = status;
            if status != Status::Protocol {
                self.reset();
            }
        }
        out
    }
}
