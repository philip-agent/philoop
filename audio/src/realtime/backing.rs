use super::Audio;

impl Audio {
    pub fn frame(&self, index: u64) -> &[f32] {
        let index = if self.visits.is_empty() {
            index
        } else {
            let i = self.visits.partition_point(|&(end, _)| end <= index);
            let Some(&(_, source)) = self.visits.get(i) else {
                return &[];
            };
            source + (index - if i == 0 { 0 } else { self.visits[i - 1].0 })
        };
        if index >= (self.data.len() / self.channels) as u64 {
            return &[];
        }
        let start = index as usize * self.channels;
        &self.data[start..start + self.channels]
    }

    pub fn add(&self, start: u64, output: &mut [f32], width: usize, gain: f32) {
        if !self.visits.is_empty() {
            for (i, dst) in output.chunks_exact_mut(width).enumerate() {
                let src = self.frame(start + i as u64);
                if src.is_empty() {
                    break;
                }
                for (j, y) in dst.iter_mut().enumerate() {
                    *y += src[if self.channels == 1 { 0 } else { j }] * gain;
                }
            }
            return;
        }
        let base = (start as usize)
            .saturating_mul(self.channels)
            .min(self.data.len());
        for (src, dst) in self.data[base..]
            .chunks_exact(self.channels)
            .zip(output.chunks_exact_mut(width))
        {
            for (j, y) in dst.iter_mut().enumerate() {
                *y += src[if self.channels == 1 { 0 } else { j }] * gain;
            }
        }
    }
}
