//! Wrap-safe, per-channel replay window shared by audio and video shards.
pub(crate) struct Window<T: Copy> {
    highest: Option<u32>,
    records: [Option<(u32, T)>; 256],
}
pub(crate) enum Admission<T> {
    Fresh,
    Duplicate(T),
    Expired,
}
impl<T: Copy> Default for Window<T> {
    fn default() -> Self {
        Self {
            highest: None,
            records: [None; 256],
        }
    }
}
impl<T: Copy> Window<T> {
    pub(crate) fn admit(&mut self, seq: u32, value: T) -> Admission<T> {
        if let Some(high) = self.highest {
            let forward = seq.wrapping_sub(high);
            if forward != 0 && forward < (1 << 31) {
                self.highest = Some(seq);
            } else if high.wrapping_sub(seq) >= 256 {
                return Admission::Expired;
            }
        } else {
            self.highest = Some(seq);
        }
        let record = &mut self.records[(seq % 256) as usize];
        if let Some((previous, old)) = *record
            && previous == seq
        {
            return Admission::Duplicate(old);
        }
        *record = Some((seq, value));
        Admission::Fresh
    }
}
