use super::Capture;

impl Capture {
    /// Copy whole interleaved frames. Never allocate, wait or overwrite a queued block.
    pub fn push(&mut self, interleaved: &[f32]) {
        debug_assert_eq!(interleaved.len() % self.channels, 0);
        for chunk in interleaved.chunks(self.block_samples) {
            if let Ok(mut block) = self.free.pop() {
                block.start = self.frames;
                block.len = chunk.len();
                block.samples[..chunk.len()].copy_from_slice(chunk);
                // SAFETY: Both rings fit the entire pool. Holding one block guarantees space.
                rtrb::Producer::push(&mut self.ready, block).expect("reserved recording slot");
            }
            self.frames += (chunk.len() / self.channels) as u64;
        }
    }
}
