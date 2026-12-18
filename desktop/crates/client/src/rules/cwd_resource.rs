#[derive(Default)]
pub struct ReadState {
    epoch: u64,
    reading: Option<u64>,
    pending: bool,
}

impl ReadState {
    pub fn begin(&mut self, invalidated: bool) -> Option<u64> {
        if self.reading.is_some() {
            self.pending |= invalidated;
            return None;
        }
        self.reading = Some(self.epoch);
        Some(self.epoch)
    }

    pub fn seed(&mut self) {
        self.epoch += 1;
    }

    pub fn complete(&mut self, epoch: u64) -> (bool, bool) {
        assert_eq!(self.reading.take(), Some(epoch));
        (epoch == self.epoch, std::mem::take(&mut self.pending))
    }
}
