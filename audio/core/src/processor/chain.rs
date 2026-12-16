//! A small portable audition, independent of the graph store.
//! For overlapping parts, buses, samples and incremental edits use Session directly.
use super::*;
use crate::session::{Edit, Output, Session};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub spec: Spec,
    pub artifact: Value,
    #[serde(default)]
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    pub format: String,
    pub rate: u32,
    pub frames: u64,
    pub chain: Vec<Stage>,
}
impl Chain {
    /// Inspect and hash only. Does not instantiate guest code.
    pub fn inspect(&self) -> Result<String> {
        ensure!(
            self.format == "philoop.chain/1"
                && (1..=384000).contains(&self.rate)
                && (1..=16_777_216).contains(&self.frames)
                && (1..=16).contains(&self.chain.len()),
            "unsupported processor chain dimensions"
        );
        let mut count = 0;
        for (i, s) in self.chain.iter().enumerate() {
            ensure!(
                (s.spec.kind == Kind::Instrument) == (i == 0),
                "expected instrument followed by effects"
            );
            count += s.events.len();
            ensure!(
                count <= 1_000_000 && s.events.last().is_none_or(|e| e.frame < self.frames),
                "events exceed chain limits"
            );
            s.spec.validate_events(&s.events)?;
            Program::verify_archive(&s.spec, &s.artifact)?;
        }
        crate::batch::digest(&serde_json::to_value(self)?)
    }

    /// Prepare a stopped session. Authorization covers the entire document,
    /// including the actual executable bytes and the score.
    pub fn prepare(&self, authorized: &str, block: usize, output: Output) -> Result<Session> {
        ensure!(
            self.inspect()? == authorized,
            "processor chain not authorized"
        );
        let mut edits = Vec::new();
        for (id, s) in self.chain.iter().rev().enumerate() {
            let id = id as u64;
            let p = Program::restore(&s.spec, &s.artifact)?;
            edits.push(Edit::Bus {
                id,
                parent: id.checked_sub(1),
                level: [1.; 2],
            });
            edits.push(Edit::Insert {
                id,
                effect: Box::new(p.scheduled(self.rate, s.events.clone())?),
            });
        }
        let mut session = Session::new(self.rate, block, output)?;
        session.submit(0, 1, edits)?;
        Ok(session)
    }

    /// Stream stereo f32. Publish only after a successful complete render.
    pub fn export(&self, authorized: &str, path: &Path) -> Result<()> {
        crate::batch::project::editable(path)?;
        let mut s = self.prepare(authorized, 128, Output::Manual)?;
        s.play(0, vec![[0, self.frames]], false)?;
        let tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        let mut w = hound::WavWriter::new(
            std::io::BufWriter::new(tmp.as_file()),
            hound::WavSpec {
                channels: 2,
                sample_rate: self.rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in (0..self.frames).step_by(4096) {
            for pair in s.pull((self.frames - i).min(4096) as usize)? {
                w.write_sample(pair[0])?;
                w.write_sample(pair[1])?;
            }
        }
        w.finalize()?;
        crate::batch::project::editable(path)?;
        tmp.persist_noclobber(path)?;
        Ok(())
    }
}
