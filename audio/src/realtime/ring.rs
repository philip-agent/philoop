use super::{Receiver, CAP};
use crate::session::Stereo;
use std::sync::atomic::Ordering::SeqCst;

impl Receiver {
    pub fn consume(&mut self, out: &mut [f32], starts: bool) {
        let d = self.link.data();
        let epoch = d.epoch.load(SeqCst);
        let read = d.read.load(SeqCst);
        let frames = (out.len() / 2) as u64;
        // SAFETY: The integer converter may split a single request. Budget for
        //   the entire callback, not only its final conversion fragment.
        if starts {
            if self.priming && self.request > 0 && d.write.load(SeqCst) >= self.request {
                self.priming = false;
            }
            self.request = 0;
        }
        self.request += frames;
        d.size.fetch_max(self.request, SeqCst);
        out.fill(0.);
        if self.priming {
            if self.request > CAP as u64 {
                d.underrun.store(self.request, SeqCst);
            }
            return;
        }
        let skip = d.skip.load(SeqCst);
        let read = if starts
            && skip > read
            && d.write.load(SeqCst).saturating_sub(skip) >= d.size.load(SeqCst)
        {
            d.jumped.store(skip, SeqCst);
            skip
        } else {
            read
        };
        if d.write.load(SeqCst).saturating_sub(read) < frames {
            d.underrun.fetch_add(frames, SeqCst);
            return;
        }
        for (i, y) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let cell = &d.samples[(read as usize + i) % CAP];
            if cell[0].load(SeqCst) == epoch {
                y.copy_from_slice(&bytemuck::cast::<u64, Stereo>(cell[1].load(SeqCst)));
            }
        }
        d.read.store(read + frames, SeqCst);
    }
}
