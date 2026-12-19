//! Adapted from the item 136 independent offscreen review fixture.
use super::*;
// Test-only software playback of the actual offscreen egui meshes.
pub(in crate::rehearsal) struct Film(
    pub(in crate::rehearsal) &'static str,
    pub(in crate::rehearsal) usize,
);
impl Film {
    pub(in crate::rehearsal) fn snap(&mut self, d: &mut Desktop, label: &str) {
        let Some(folder) = std::env::var_os("PHILOOP_TRACE_DIR") else {
            return;
        };
        let ctx = d.app.ctx.clone();
        let mut frame = d.frame_output(vec![], false);
        let mut add = |shape| {
            frame.shapes.push(epaint::ClippedShape {
                clip_rect: Rect::EVERYTHING,
                shape,
            })
        };
        // A still without a caption shows the frame alone.
        if !label.is_empty() {
            add(Shape::rect_filled(
                rect(0., 873., 1536., 40.),
                0.,
                Color32::from_rgb(4, 42, 63),
            ));
            add(ctx.fonts(|f| {
                Shape::text(
                    f,
                    pos2(20., 893.),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::monospace(20.),
                    Color32::WHITE,
                )
            }));
        }
        if let Some(p) = ctx.pointer_latest_pos() {
            add(Shape::circle_stroke(
                p,
                13.,
                Stroke::new(3f32, Color32::from_rgb(7, 219, 251)),
            ));
            add(Shape::circle_filled(
                p,
                if ctx.input(|i| i.pointer.any_down()) {
                    6.
                } else {
                    2.
                },
                Color32::WHITE,
            ));
        }
        let tris = ctx.tessellate(frame.shapes, frame.pixels_per_point);
        let tex = ctx.fonts(|f| f.image());
        let mut rgb = vec![0u8; 1536 * 960 * 3];
        for t in tris {
            let epaint::Primitive::Mesh(m) = t.primitive else {
                continue;
            };
            for v in m.indices.as_chunks::<3>().0 {
                let [a, b, c] = [0, 1, 2].map(|i| m.vertices[v[i] as usize]);
                let r = Rect::from_two_pos(a.pos, b.pos)
                    .union(Rect::from_two_pos(c.pos, c.pos))
                    .intersect(t.clip_rect)
                    .intersect(rect(0., 0., 1536., 960.));
                let u = b.pos - a.pos;
                let w = c.pos - a.pos;
                let det = u.x * w.y - u.y * w.x;
                if det.abs() < 0.0001 {
                    continue;
                }
                for y in r.min.y as usize..r.max.y.ceil() as usize {
                    for x in r.min.x as usize..r.max.x.ceil() as usize {
                        let z = pos2(x as f32 + 0.5, y as f32 + 0.5) - a.pos;
                        let j = (z.x * w.y - z.y * w.x) / det;
                        let k = (z.y * u.x - z.x * u.y) / det;
                        let i = 1. - j - k;
                        if i < 0. || j < 0. || k < 0. {
                            continue;
                        }
                        let uv = a.uv.to_vec2() * i + b.uv.to_vec2() * j + c.uv.to_vec2() * k;
                        let mask = tex
                            .pixels
                            .get(
                                (uv.x * tex.size[0] as f32) as usize
                                    + (uv.y * tex.size[1] as f32) as usize * tex.size[0],
                            )
                            .copied()
                            .unwrap_or(1.);
                        let ch = |n: usize| {
                            mask * (i * a.color[n] as f32
                                + j * b.color[n] as f32
                                + k * c.color[n] as f32)
                        };
                        let alpha = ch(3) / 255.;
                        for n in 0..3 {
                            let dest = &mut rgb[(1536 * y + x) * 3 + n];
                            *dest = (ch(n) + *dest as f32 * (1. - alpha)) as u8
                        }
                    }
                }
            }
        }
        let path = PathBuf::from(folder).join(format!("{}{:03}.rgb", self.0, self.1));
        self.1 += 1;
        std::fs::write(path, rgb).unwrap();
    }
}
