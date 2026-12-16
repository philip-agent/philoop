//! Track which future visits need the state preceding their first frame.
//! Airlathe owns the state itself. No samples or guest state live here.
use crate::{score::Score, Session};
use serde_json::Value;

pub(crate) struct Selection {
    pub epoch: u64,
    pub dirty: bool,
    pub preview_start: Option<u64>,
    // Greatest prefix end of this and subsequent visits, computed once
    // so that a fader gesture never scans a long visit list.
    remaining: Vec<u64>,
    first: usize,
    queued_at: u64,
}

impl Selection {
    pub fn new(epoch: u64, visits: &[[u64; 2]], first: usize, queued_at: u64) -> Self {
        let mut remaining = vec![0; visits.len() + 1];
        for (i, visit) in visits.iter().enumerate().rev() {
            remaining[i] = remaining[i + 1].max(visit[0]);
        }
        Self {
            epoch,
            dirty: false,
            preview_start: None,
            remaining,
            first,
            queued_at,
        }
    }
}

fn onset(score: &Score, edit: &Value) -> Option<u64> {
    let p = &edit["path"];
    let kind = p[0].as_str()?;
    let id = p[1].as_str()?;
    match kind {
        // Faders and solo/mute come after the track's stateful inserts.
        "tracks" | "playlist" => None,
        "instruments" | "effects" => Some(0),
        "notes" | "clips" => {
            // Include both old and new onsets for a move or deletion.
            let prior = if p[2] == "span" {
                &edit["value"]
            } else {
                &edit["value"]["span"]
            };
            [prior, &score.raw[kind][id]["span"]]
                .into_iter()
                .filter_map(|span| score.span(span).ok().map(|[a, _]| a))
                .min()
        }
        _ => Some(0),
    }
}

impl Session {
    pub(crate) fn preview_start(&self) -> Option<u64> {
        self.preview.as_ref().and_then(|p| {
            p.edits
                .iter()
                .chain(&p.inverse)
                .filter_map(|e| onset(&self.score, e))
                .min()
        })
    }

    pub(crate) fn invalidate_prefix(&mut self, edits: &[Value], inverse: &[Value]) {
        let Some(audio) = &mut self.audio else { return };
        let Some(route) = &mut audio.selection else {
            return;
        };
        if route.epoch != self.stop.epoch() || route.remaining[0] == 0 {
            return;
        }
        let Some(start) = edits
            .iter()
            .chain(inverse)
            .filter_map(|e| onset(&self.score, e))
            .chain(route.preview_start.take())
            .min()
        else {
            return;
        };
        if start >= route.remaining[0] {
            return;
        }
        route.dirty = true;
        let status = audio.engine.status();
        let next = if status.clock == route.queued_at {
            route.first + 1
        } else {
            status.visit + 1
        };
        if audio.repeat || start < route.remaining.get(next).copied().unwrap_or(0) {
            self.stop.stop();
            self.context_invalidated_at = Some(self.version);
            audio.selection = None;
        }
    }
}
