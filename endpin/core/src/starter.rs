//! Compiler-free, versioned Keys, Pad, Bass and Pluck.
//! Keep the reviewed source immutable. Future versions need their own
//! implementation and digest so an archived song keeps its original sound.
mod v1;

use crate::{Processor, Registry, Voice};
use sha2::{Digest, Sha256};
use std::sync::{Arc, LazyLock};

/// Archive these exact bytes as a pinned relative file on a native node.
pub const SOURCE: &str = include_str!("starter/v1.rs");
pub const VERSION: u32 = 1;

// Both line endings were in circulation. Match the complete verified file
// digest, without normalizing or executing any data supplied by a project.
pub(crate) static DIGESTS: LazyLock<[String; 2]> = LazyLock::new(|| {
    let lf = SOURCE.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    [lf, crlf].map(|source| format!("{:x}", Sha256::digest(source)))
});

pub(crate) fn resolve(digest: &str) -> Option<Arc<dyn Processor>> {
    DIGESTS
        .iter()
        .any(|d| d == digest)
        .then(|| Arc::new(v1::Starter) as Arc<dyn Processor>)
}

/// The standard registry includes the starter. Project-supplied compiled
/// processors still require the caller's explicit identity approvals.
pub fn registry() -> Registry {
    Registry::default()
}

/// Independent reference pitch for an explicit audition (MIDI pitch, rate).
pub struct Reference(pub f64, pub u64);
impl Voice for Reference {
    fn sample(&self, age: u64) -> [f32; 2] {
        let t = age as f64 / self.1 as f64;
        let envelope = (t * 200.).min(1.).min(((0.18 - t) * 100.).max(0.));
        [(0.08 * envelope * (v1::frequency(self.0) * t).sin()) as f32; 2]
    }
}

#[cfg(test)]
mod tests {
    use super::{v1::Starter, DIGESTS};

    #[test]
    fn v1_matches_the_reviewed_lf_and_crlf_files() {
        assert_eq!(
            DIGESTS[0],
            "9d7daf67eef48b363e1d486891616541c3e4f72c7abb36d30eeb996a39115547"
        );
        assert_eq!(
            DIGESTS[1],
            "f26ce661dbd763211b8e2b4f1efd409f87e88659a3a2231844be6622b4ef9080"
        );
    }
    #[test]
    fn both_roles_validate_the_starter_contract_before_any_notes() {
        use endpin_session::Processor;
        use serde_json::json;
        let supported = json!({"params":{"voice":"Bass"}, "inputs":{}, "automation":{},
                           "capabilities":{"channels":2}, "events":[]});
        assert!(Starter.effect(&supported, 48000, 4096).is_ok());
        assert!(Starter.insert(&supported, 48000, 4096).is_ok());
        for bad in [
            json!({"params":{"voice":"Unknown","delay":128}}),
            json!({"params":{"voice":"Keys"}}),
            json!({"params":{"voice":"Pad","delay":1.5}}),
            json!({"params":{"voice":"Bass"},"capabilities":{"channels":1}}),
            json!({"params":{"voice":"Bass"},"capabilities":{"block":128}}),
            json!({"params":{"voice":"Bass"},"capabilities":{"range":true}}),
        ] {
            assert!(Starter.effect(&bad, 48000, 4096).is_err(), "{bad}");
            assert!(Starter.insert(&bad, 48000, 4096).is_err(), "{bad}");
        }
    }

    #[test]
    fn a4_timbres_keep_their_attacks_releases_and_stereo_echoes() {
        use endpin_session::Processor;
        use serde_json::json;
        // Reference samples at 1/60 second, before the first echo. Pad
        // is still in its long attack. Other voices have reached full level.
        for (name, tail, level) in [
            ("Keys", 34560, 0.16421641),
            ("Pad", 40800, 0.00495610),
            ("Bass", 4320, 0.15451998),
            ("Pluck", 16800, 0.08367866),
        ] {
            let spec = json!({"params":{"voice":name,"delay":1200}});
            let note = json!({"pitch":69,"velocity":110});
            let (voice, release) = Starter
                .voice(&spec, "n", &note, [0, 2400], 48000, 48000)
                .unwrap();
            assert_eq!(release, tail);
            assert_eq!(voice.sample(0), [0.; 2]);
            for x in voice.sample(800) {
                assert!((x - level).abs() < 1e-6, "{name} sample {x}");
            }
            assert_eq!(voice.sample(2400 + tail), [0.; 2]);
            let mut bus = Starter.effect(&spec, 48000, 48000).unwrap().unwrap();
            for frame in 0..=4800 {
                let input = if frame == 0 { [1.; 2] } else { [0.; 2] };
                let expected = match (name, frame) {
                    ("Bass", _) => input,
                    (_, 1200) => [0., 0.24],
                    (_, 2400) => [0.15, 0.],
                    (_, 3600) => [0., 0.09],
                    (_, 4800) => [0.055, 0.],
                    _ => input,
                };
                assert_eq!(bus.tick(frame, input), expected, "{name} frame {frame}");
            }
        }
    }
}
