use super::*;

/// Keep one mesh per dense lane while zoomed out to sub-pixel events.
/// Edits invalidate only the lane containing the changed note. Selection,
/// erasing and zooming in retain individual outlines, handles and labels.
#[derive(PartialEq)]
struct Projection {
    roll: Rect,
    from: f64,
    span: f64,
    high: i32,
    row: f32,
    color: Color32,
}
pub struct Overview {
    projection: Projection,
    mesh: Arc<epaint::Mesh>,
}

fn overview(roll: &Painter, v: &View, track: &Track, color: Color32) {
    let projection = Projection {
        roll: v.roll,
        from: v.from,
        span: v.span,
        high: v.high,
        row: v.row,
        color,
    };
    let mut entry = track.index.overview.lock().unwrap();
    if entry
        .as_ref()
        .is_none_or(|cache| cache.projection != projection)
    {
        let mut mesh = epaint::Mesh::default();
        for n in track.visible(
            v.frame(v.field.left() - 3., u64::MAX),
            v.frame(v.field.right() + 3., u64::MAX),
        ) {
            let r = v.note(n);
            if r.intersects(v.roll) {
                mesh.add_colored_rect(r, blend(BG, color, 0.56 + n.velocity as f32 / 300.));
            }
        }
        *entry = Some(Overview {
            projection,
            mesh: Arc::new(mesh),
        });
    }
    roll.add(Shape::Mesh(entry.as_ref().unwrap().mesh.clone()));
}

fn note_mark(p: &Painter, v: &View, n: &Note, tint: Color32, selected: bool) {
    let r = v.note(n);
    if !r.intersects(p.clip_rect()) {
        return;
    }
    let color = blend(BG, tint, 0.56 + n.velocity as f32 / 300.);
    let radius = (r.height() * 0.48).round() as u8;
    if selected {
        p.block(r.expand(3.), radius + 2, tint.gamma_multiply(0.23));
        p.outline(r.expand(1.6), radius + 1, WHITE);
    }
    p.block(r, radius, if selected { tint } else { color });
    if r.width() > 5. {
        let head = r.height().min(r.width() * 0.53);
        p.block(
            rect(r.left(), r.top(), head, r.height()),
            radius,
            blend(color, WHITE, 0.27),
        );
    }
    if r.width() > 38. && r.height() > 11.5 {
        p.bold(
            r.left_center() + vec2(6., -0.5),
            Align2::LEFT_CENTER,
            &note_name(n.pitch),
            10.,
            DARK,
        );
    }
}

fn waveform(p: &Painter, r: Rect, samples: &[f32], color: Color32) {
    let visible = r.intersect(p.clip_rect());
    if !visible.is_positive() {
        return;
    }
    p.rule(
        r.left_center(),
        r.right_center(),
        color.gamma_multiply(0.42),
    );
    if samples.is_empty() {
        p.outline(r, 3, color);
        return;
    }
    let scale = samples.len() as f32 / r.width();
    let mut x = visible.left();
    while x < visible.right() {
        let lo = (((x - r.left()) * scale) as usize).min(samples.len() - 1);
        let hi = (((x + 1.8 - r.left()) * scale) as usize).clamp(lo + 1, samples.len());
        let height = samples[lo..hi].iter().copied().fold(0., f32::max) * r.height() * 0.45;
        p.block(
            rect(x, r.center().y - height, 1.3, 2. * height + 1.),
            1,
            color,
        );
        x += 1.85;
    }
}

impl Studio {
    fn ruler(&self, p: &Painter, s: &Song, v: &View) {
        let f = v.field;
        let top = f.top();
        let min = v.span * 78. / f.width() as f64;
        let unit = if min < s.rate as f64 * 0.001 {
            1.
        } else {
            s.rate as f64
        };
        let base = 10_f64.powf((min / unit).log10().floor());
        let step = ([1., 2., 5., 10.]
            .into_iter()
            .map(|n| n * base * unit)
            .find(|&val| val >= min)
            .unwrap_or(min))
        .max(1.);
        let start = (v.from / step).floor();
        for i in 0..=((v.span / step).ceil() as i32 + 1) * 4 {
            let val = (start + i as f64 / 4.) * step;
            let a = val.round() as u64;
            let x = v.x(a);
            if x < f.left() - 0.1 || x > f.right() + 0.1 {
                continue;
            }
            let major = i % 4 == 0;
            p.rule(
                pos2(x, top + if major { 22. } else { 27. }),
                pos2(x, top + 32.),
                if major { QUIET } else { LINE },
            );
            if !major {
                continue;
            }
            let t = time(a, s.rate);
            let name = if step >= s.rate as f64 {
                t[..t.len() - 4].to_owned()
            } else if unit == 1. {
                a.to_string()
            } else {
                t
            };
            let right = f.right() - x;
            if right > 36. || right.abs() < 0.1 {
                p.label(
                    pos2(x.clamp(f.left() + 14., f.right() - 17.), top + 12.),
                    Align2::CENTER_CENTER,
                    &name,
                    11.5,
                    QUIET,
                );
            }
        }
        if self.canvas.grid {
            let mut prev = -100.;
            let snap = self.canvas.snap.max(1) as u64;
            let first = s.grid.index(v.frame(f.left(), s.horizon)) / snap * snap;
            let last = s.grid.index(v.frame(f.right(), s.horizon));
            // Draw lines at least six pixels apart, in whole snap steps.
            let gap = f64::from(v.x(s.grid.frame(last + 1)) - v.x(s.grid.frame(first)))
                / (last + 1 - first) as f64;
            let mut stride = snap;
            while (stride as f64) * gap < 6. && stride < 1 << 40 {
                stride *= 2;
            }
            for j in (first..=last).step_by(stride as usize) {
                let x = v.x(s.grid.frame(j));
                if x < f.left() || x - prev < 6. {
                    continue;
                }
                let color = if j % 4 == 0 {
                    rgb(0x373842)
                } else {
                    rgb(0x23242b)
                };
                p.rule(pos2(x, top + 33.), pos2(x, f.bottom()), color);
                prev = x;
            }
        }
        {
            // Dim the empty bars after the end. Writing there makes the song
            // longer, and playback runs on into them.
            let end = v.x(s.frames);
            if end < f.right() {
                let left = end.max(f.left());
                p.block(
                    rect(left, top + 33., f.right() - left, f.bottom() - top - 33.),
                    0,
                    Color32::from_black_alpha(46),
                );
                if end >= f.left() {
                    p.rule(pos2(end, top + 22.), pos2(end, f.bottom()), QUIET);
                    p.label(
                        pos2(end + 4., top + 44.),
                        Align2::LEFT_CENTER,
                        "End",
                        12.,
                        QUIET,
                    );
                }
            }
        }
        for (j, name) in self.order.iter().enumerate() {
            if let Some(region) = s.regions.iter().find(|r| r.name == *name) {
                let x = v.x(region.start);
                if (f.left()..f.right()).contains(&x) {
                    p.bold(
                        pos2(x + 5., top + 44.),
                        Align2::LEFT_CENTER,
                        &format!("{}  {}", j + 1, region.name),
                        12.,
                        ACCENT,
                    );
                }
            }
        }
        let passage = |a, b| {
            let left = v.x(a).max(f.left());
            let right = v.x(b).min(f.right());
            if right <= left {
                return;
            }
            let area = rect(left, top, right - left, f.height());
            p.block(area, 0, ACCENT.gamma_multiply(0.075));
            p.block(rect(left, top, right - left, 2.), 0, ACCENT);
            for x in [left, right] {
                p.rule(
                    pos2(x, top),
                    pos2(x, f.bottom()),
                    ACCENT.gamma_multiply(0.65),
                );
                p.block(rect(x - 2., top, 4., 10.), 1, ACCENT);
            }
        };
        if let Some([a, b]) = self.range {
            passage(a, b);
        }
        for region in s
            .regions
            .iter()
            .filter(|region| self.order.contains(&region.name))
        {
            passage(region.start, region.end);
        }
    }

    pub(super) fn paint_field(&self, ui: &Ui, s: &Song, body: Rect, v: &View) {
        let p = ui.painter().with_clip_rect(body);
        let f = v.field;
        p.block(body, 0, BG);
        self.ruler(&p, s, v);
        let hover = ui
            .input(|i| i.pointer.hover_pos())
            .filter(|pt| v.roll.contains(*pt) && ui.is_enabled());
        for pitch in 0..128 {
            let y = v.y(pitch);
            if y < v.roll.top() || y > v.roll.bottom() {
                continue;
            }
            let label = pitch % 12 == 0;
            let hot = hover.is_some_and(|pt| v.pitch(pt.y) == pitch);
            if label || hot {
                p.label(
                    pos2(body.left() + 21., y),
                    Align2::CENTER_CENTER,
                    &note_name(pitch),
                    11.,
                    if hot { WHITE } else { QUIET },
                );
                p.rule(
                    pos2(f.left(), y),
                    pos2(f.right(), y),
                    if hot { rgb(0x393941) } else { rgb(0x26272e) },
                );
            } else if pitch % 2 == 0 {
                p.circle_filled(pos2(f.left() - 6., y), 1., rgb(0x494950));
            }
        }
        let roll = p.with_clip_rect(v.roll);
        let drag = self.canvas.drag.as_ref().map(|d| &d.kind);
        for &i in &v.layers {
            let track = &s.tracks[i];
            let active = i == self.track;
            let mut color = COLORS[i % COLORS.len()];
            if track.mute {
                color = blend(BG, color, 0.36);
            }
            if !active {
                color = blend(BG, color, 0.79);
            }
            if track.notes.len() >= 1024
                && v.x(track.longest()) - v.x(0) < 3.
                && (!active || self.canvas.ids.is_empty())
                && self.canvas.eraser.notes.is_empty()
            {
                overview(&roll, v, track, color);
                continue;
            }
            let notes: Vec<_> = track
                .visible(
                    v.frame(f.left() - 3., s.horizon),
                    v.frame(f.right() + 3., s.horizon),
                )
                .filter(|n| v.x(n.start) < f.right() + 2. && v.x(n.end) > f.left() - 2.)
                .filter(|n| !self.canvas.eraser.notes.contains(&n.id))
                .collect();
            if active
                && !matches!(drag, Some(Motion::Notes(..)))
                && notes.windows(2).all(|n| n[0].end <= n[1].start)
            {
                // A light contour connects consecutive attacks in a single voice.
                for pair in notes.windows(2) {
                    if pair[1].start - pair[0].end > s.rate / 2 {
                        continue;
                    }
                    let from = v.note(pair[0]).right_center();
                    let to = v.note(pair[1]).left_center();
                    if to.x - from.x > 140. {
                        continue;
                    }
                    let mid = (from.x + to.x) * 0.5;
                    let points = [from, pos2(mid, from.y), pos2(mid, to.y), to];
                    roll.add(epaint::CubicBezierShape::from_points_stroke(
                        points,
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(1.3_f32, color.gamma_multiply(0.34)),
                    ));
                }
            }
            for n in notes {
                let selected = active && self.canvas.ids.contains(&n.id);
                if selected && matches!(drag, Some(Motion::Notes(..))) {
                    continue;
                }
                note_mark(&roll, v, n, color, selected);
            }
        }
        if s.tracks
            .iter()
            .all(|t| t.notes.is_empty() && t.clips.is_empty())
        {
            let center = v.roll.center();
            roll.bold(
                center - vec2(0., 14.),
                Align2::CENTER_CENTER,
                "Draw your first phrase",
                20.,
                WHITE,
            );
            roll.label(
                center + vec2(0., 15.),
                Align2::CENTER_CENTER,
                "Press 2 and drag, or double-click to place a note",
                14.,
                QUIET,
            );
        }
        let tint = COLORS[self.track % COLORS.len()];
        if let Some(Motion::Notes(_, notes, ..) | Motion::Ink(notes, _)) = drag {
            for n in notes {
                note_mark(&roll, v, n, tint, true);
            }
        }
        if let Some(Gesture {
            kind: Motion::Box,
            origin,
            point,
        }) = &self.canvas.drag
        {
            let box_r = Rect::from_two_pos(*origin, *point);
            roll.block(box_r, 2, tint.gamma_multiply(0.13));
            roll.outline(box_r, 2, tint);
        }
        for &(i, band) in &v.audio {
            let t = &s.tracks[i];
            let color = COLORS[i % COLORS.len()];
            let ink = if t.mute { blend(BG, color, 0.3) } else { color };
            p.rule(band.left_center(), band.right_center(), rgb(0x303139));
            p.label(
                pos2(body.left() + 22., band.center().y),
                Align2::CENTER_CENTER,
                icon(i, false),
                17.,
                ink,
            );
            let band_p = p.with_clip_rect(band);
            for clip in &t.clips {
                if self.canvas.eraser.clips.contains(&clip.id) {
                    continue;
                }
                let selected = self.canvas.clip.as_ref() == Some(&clip.id);
                let mut r = v.clip(band, clip.start, clip.end);
                if let Some(Motion::Clip(id, a, b, to)) = drag {
                    if *id == clip.id {
                        r = v.clip(band, *to, *to + (*b - *a));
                    }
                }
                if selected {
                    band_p.block(r, 6, color.gamma_multiply(0.09));
                    band_p.outline(r, 6, color);
                }
                waveform(&band_p, r, &clip.wave, ink);
            }
        }
        if self.canvas.erasing() {
            if let Some(pt) = ui
                .input(|i| i.pointer.hover_pos())
                .filter(|pt| f.contains(*pt))
            {
                let badge = pt + vec2(17., 17.);
                p.circle_filled(badge, 11., ACCENT);
                p.label(badge, Align2::CENTER_CENTER, ph::ERASER, 15., DARK);
            }
        } else if let Some(pt) = hover {
            let raw = v.frame(pt.x, s.horizon);
            let step = if ui.input(|i| i.modifiers.alt) {
                0
            } else {
                self.canvas.snap
            };
            let x = v.x(s.grid.snap(raw, step));
            if x >= f.left() && x <= f.right() {
                p.rule(
                    pos2(x, v.roll.top()),
                    pos2(x, f.bottom()),
                    WHITE.gamma_multiply(0.13),
                );
            }
        }
        let x = v.x(self.position);
        if x >= f.left() && x <= f.right() {
            let y = f.top() + 22.;
            p.line_segment(
                [pos2(x, y + 6.), pos2(x, f.bottom())],
                Stroke::new(1.4_f32, ACCENT),
            );
            p.add(Shape::convex_polygon(
                vec![
                    pos2(x - 5., y),
                    pos2(x + 5., y),
                    pos2(x + 5., y + 6.),
                    pos2(x, y + 11.),
                    pos2(x - 5., y + 6.),
                ],
                ACCENT,
                Stroke::NONE,
            ));
        }
    }
}
