//! Crisp supersampled brand marks for local agent harnesses (Codex,
//! Antigravity, Claude) and offline file-only sessions. Each mark is
//! rasterized once at the exact physical pixel size with 4×4 analytical
//! supersampling and cached as an egui `TextureHandle` so it stays razor-sharp
//! at every DPI without external asset files or extra crates.
use crate::style::*;
use eframe::egui::*;
use egui_phosphor::regular as ph;
use std::collections::HashMap;

const UV_FULL: Rect = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));

/// Map a display harness name (as recorded in a reply turn) to its provider ID.
pub(crate) fn id_for_name(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "codex" => Some("codex"),
        "antigravity" | "agy" => Some("agy"),
        "claude" | "claude code" => Some("claude"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mark {
    Codex,
    Antigravity,
    Claude,
}

#[derive(Clone, Default)]
struct Cache(HashMap<(Mark, usize), TextureHandle>);

/// Paint the icon for a harness ID (`Some("codex")`, `Some("agy")`, …) or an
/// offline file-only session (`None`), centered at `center` within `size` pt.
pub(crate) fn paint(p: &Painter, center: Pos2, size: f32, provider_id: Option<&str>, muted: bool) {
    let mark = match provider_id {
        Some("codex") => Some(Mark::Codex),
        Some("agy") => Some(Mark::Antigravity),
        Some("claude") => Some(Mark::Claude),
        None => {
            let color = if muted { LINE } else { QUIET };
            p.label(
                center,
                Align2::CENTER_CENTER,
                ph::FILE_TEXT,
                size * 0.92,
                color,
            );
            return;
        }
        Some(_) => {
            let color = if muted { QUIET } else { rgb(0xd5d5db) };
            p.label(
                center,
                Align2::CENTER_CENTER,
                ph::CHAT_CIRCLE_DOTS,
                size * 0.92,
                color,
            );
            return;
        }
    };
    let Some(mark) = mark else { return };
    let ctx = p.ctx();
    let ppp = ctx.pixels_per_point().max(1.);
    let px = (size * ppp).round().clamp(14., 96.) as usize;
    let tex = cached_texture(ctx, mark, px);
    // Snap to physical pixel boundaries so 1:1 texels stay razor sharp.
    let draw_size = px as f32 / ppp;
    let min_x = ((center.x - draw_size * 0.5) * ppp).round() / ppp;
    let min_y = ((center.y - draw_size * 0.5) * ppp).round() / ppp;
    let r = Rect::from_min_size(pos2(min_x, min_y), vec2(draw_size, draw_size));
    let tint = if muted {
        Color32::from_white_alpha(120)
    } else {
        Color32::WHITE
    };
    p.image(tex.id(), r, UV_FULL, tint);
}

/// Allocate a square slot and paint the harness icon inside it.
pub(crate) fn widget(ui: &mut Ui, size: f32, provider_id: Option<&str>, muted: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint(ui.painter(), rect.center(), size, provider_id, muted);
    rect
}

fn cached_texture(ctx: &Context, mark: Mark, px: usize) -> TextureHandle {
    let key = Id::new("philoop-agent-brand-cache");
    if let Some(existing) = ctx.data(|d| {
        d.get_temp::<Cache>(key)
            .and_then(|cache| cache.0.get(&(mark, px)).cloned())
    }) {
        return existing;
    }
    let image = match mark {
        Mark::Codex => raster_codex(px),
        Mark::Antigravity => raster_antigravity(px),
        Mark::Claude => raster_claude(px),
    };
    let handle = ctx.load_texture(
        format!("agent-brand-{mark:?}-{px}"),
        image,
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| {
        let mut cache = d.get_temp::<Cache>(key).unwrap_or_default();
        cache.0.insert((mark, px), handle.clone());
        d.insert_temp(key, cache);
    });
    handle
}

fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-12 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0., 1.);
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn cubic(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let u = 1. - t;
    u * u * u * p0 + 3. * u * u * t * p1 + 3. * u * t * t * p2 + t * t * t * p3
}

/// Signed distance to a multi-loop even-odd polygon (negative inside).
fn even_odd_sdf(loops: &[Vec<[f32; 2]>], x: f32, y: f32) -> f32 {
    let mut min_d = f32::MAX;
    let mut inside = false;
    for poly in loops {
        let n = poly.len();
        for i in 0..n {
            let j = if i == 0 { n - 1 } else { i - 1 };
            let [ax, ay] = poly[j];
            let [bx, by] = poly[i];
            let d = dist_seg(x, y, ax, ay, bx, by);
            if d < min_d {
                min_d = d;
            }
            if (ay > y) != (by > y) {
                let x_hit = (bx - ax) * (y - ay) / (by - ay) + ax;
                if x < x_hit {
                    inside = !inside;
                }
            }
        }
    }
    if inside {
        -min_d
    } else {
        min_d
    }
}

/// Exact 6-fold symmetric OpenAI / Codex blossom: outer 6-arc scalloped
/// boundary, 6 rotated inner petal holes and central regular hexagon hole.
fn codex_loops() -> Vec<Vec<[f32; 2]>> {
    let sc = 1. / 12.6;
    let cx = 1.260_f32;
    let cy = 5.935_f32;
    let r_out = 6.015_f32;
    let r_in = 4.495_f32;
    let d_center = (cx * cx + cy * cy).sqrt();
    let cos60 = 0.5_f32;
    let sin60 = 3_f32.sqrt() * 0.5;
    let delta = ((d_center * 0.5) / r_out).clamp(-1., 1.).acos();
    let cx_n = cx * cos60 - cy * sin60;
    let cy_n = cx * sin60 + cy * cos60;
    let cx_p = cx * cos60 + cy * sin60;
    let cy_p = -cx * sin60 + cy * cos60;
    let pick_outer = |mid: f32| -> f32 {
        let a1 = mid + delta;
        let a2 = mid - delta;
        let r1 = (cx + r_out * a1.cos()).powi(2) + (cy + r_out * a1.sin()).powi(2);
        let r2 = (cx + r_out * a2.cos()).powi(2) + (cy + r_out * a2.sin()).powi(2);
        if r1 > r2 {
            a1
        } else {
            a2
        }
    };
    let a_start = pick_outer((cy_p - cy).atan2(cx_p - cx));
    let mut a_end = pick_outer((cy_n - cy).atan2(cx_n - cx));
    while a_end < a_start {
        a_end += std::f32::consts::TAU;
    }

    let mut loops = Vec::with_capacity(8);

    // 1. Outer scalloped boundary.
    let mut outer = Vec::with_capacity(6 * 16);
    for k in 0..6 {
        let rot = k as f32 * std::f32::consts::FRAC_PI_3;
        let (sr, cr) = rot.sin_cos();
        for s in 0..16 {
            let th = a_start + (a_end - a_start) * (s as f32 / 16.);
            let lx = cx + r_out * th.cos();
            let ly = cy + r_out * th.sin();
            outer.push([(lx * cr - ly * sr) * sc, (lx * sr + ly * cr) * sc]);
        }
    }
    loops.push(outer);

    // 2. Central regular hexagon hole.
    let mut hex = Vec::with_capacity(6);
    for k in 0..6 {
        let ang = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::FRAC_PI_3;
        hex.push([3.00 * ang.cos() * sc, 3.00 * ang.sin() * sc]);
    }
    loops.push(hex);

    // 3. Six symmetric inner petal holes.
    let mut template = Vec::with_capacity(24);
    let h_end = (9.3884_f32 - cy).atan2(-1.6165_f32 - cx);
    for s in 0..=18 {
        let th = h_end * (s as f32 / 18.);
        template.push([cx + r_in * th.cos(), cy + r_in * th.sin()]);
    }
    template.extend_from_slice(&[
        [3.3037, 6.5498],
        [3.6964, 5.8685],
        [3.6964, -0.8684],
        [5.7164, 0.3002],
        [5.7544, 0.3522],
    ]);
    for k in 0..6 {
        let rot = k as f32 * std::f32::consts::FRAC_PI_3;
        let (sr, cr) = rot.sin_cos();
        loops.push(
            template
                .iter()
                .map(|&[px, py]| [(px * cr - py * sr) * sc, (px * sr + py * cr) * sc])
                .collect(),
        );
    }

    loops
}

fn raster_codex(size: usize) -> ColorImage {
    let loops = codex_loops();
    let mut pixels = vec![Color32::TRANSPARENT; size * size];
    let inv = 1. / size as f32;
    let aa = 1.0 * inv;
    for py in 0..size {
        for px in 0..size {
            let mut cov = 0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((px as f32 + (sx as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let v = ((py as f32 + (sy as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let sd = even_odd_sdf(&loops, u, v);
                    cov += (0.5 - sd / aa).clamp(0., 1.);
                }
            }
            let alpha = ((cov / 16.) * 255.).round().clamp(0., 255.) as u8;
            if alpha > 0 {
                pixels[py * size + px] = Color32::from_rgba_unmultiplied(236, 236, 242, alpha);
            }
        }
    }
    ColorImage {
        size: [size, size],
        pixels,
    }
}

/// Sculpted Antigravity curved A-arch silhouette with vibrant multi-stop 2D
/// radial glow matching Orca's Antigravity icon.
fn antigravity_loop() -> Vec<[f32; 2]> {
    let mut poly = Vec::with_capacity(130);
    const N: usize = 24;
    for i in 0..=N {
        let t = i as f32 / N as f32;
        poly.push([
            cubic(-0.88, -0.54, -0.38, 0.0, t),
            cubic(0.84, 0.22, -0.90, -0.90, t),
        ]);
    }
    for i in 1..=N {
        let t = i as f32 / N as f32;
        poly.push([
            cubic(0.0, 0.38, 0.54, 0.88, t),
            cubic(-0.90, -0.90, 0.22, 0.84, t),
        ]);
    }
    for i in 1..=8 {
        let t = i as f32 / 8.;
        poly.push([
            cubic(0.88, 0.88, 0.68, 0.56, t),
            cubic(0.84, 0.94, 0.94, 0.84, t),
        ]);
    }
    for i in 1..=N {
        let t = i as f32 / N as f32;
        poly.push([
            cubic(0.56, 0.28, 0.14, 0.0, t),
            cubic(0.84, 0.26, 0.22, 0.22, t),
        ]);
    }
    for i in 1..=N {
        let t = i as f32 / N as f32;
        poly.push([
            cubic(0.0, -0.14, -0.28, -0.56, t),
            cubic(0.22, 0.22, 0.26, 0.84, t),
        ]);
    }
    for i in 1..8 {
        let t = i as f32 / 8.;
        poly.push([
            cubic(-0.56, -0.68, -0.88, -0.88, t),
            cubic(0.84, 0.94, 0.94, 0.84, t),
        ]);
    }
    poly
}

fn raster_antigravity(size: usize) -> ColorImage {
    let loops = [antigravity_loop()];
    let anchors: [[f32; 7]; 6] = [
        [-0.04, -0.80, 255., 204., 16., 0.30, 2.2],
        [-0.36, -0.36, 46., 214., 96., 0.32, 1.7],
        [0.28, -0.44, 252., 76., 64., 0.32, 2.2],
        [-0.62, 0.58, 24., 158., 255., 0.44, 1.6],
        [0.00, 0.12, 48., 146., 255., 0.42, 1.2],
        [0.58, 0.56, 64., 124., 255., 0.44, 1.6],
    ];
    let mut pixels = vec![Color32::TRANSPARENT; size * size];
    let inv = 1. / size as f32;
    let aa = 1.0 * inv;
    for py in 0..size {
        for px in 0..size {
            let mut cov = 0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((px as f32 + (sx as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let v = ((py as f32 + (sy as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let sd = even_odd_sdf(&loops, u, v);
                    cov += (0.5 - sd / aa).clamp(0., 1.);
                }
            }
            let alpha = ((cov / 16.) * 255.).round().clamp(0., 255.) as u8;
            if alpha == 0 {
                continue;
            }
            let u = ((px as f32 + 0.5) * inv) * 2. - 1.;
            let v = ((py as f32 + 0.5) * inv) * 2. - 1.;
            let (mut sr, mut sg, mut sb, mut sw) = (0_f32, 0_f32, 0_f32, 0_f32);
            for [ax, ay, r, g, b, sig, gain] in anchors {
                let d2 = (u - ax).powi(2) + (v - ay).powi(2);
                let w = gain * (-d2 / (2. * sig * sig)).exp();
                sr += w * r;
                sg += w * g;
                sb += w * b;
                sw += w;
            }
            pixels[py * size + px] = Color32::from_rgba_unmultiplied(
                (sr / sw).round().clamp(0., 255.) as u8,
                (sg / sw).round().clamp(0., 255.) as u8,
                (sb / sw).round().clamp(0., 255.) as u8,
                alpha,
            );
        }
    }
    ColorImage {
        size: [size, size],
        pixels,
    }
}

/// Claude's warm terracotta 12-ray starburst mark.
fn raster_claude(size: usize) -> ColorImage {
    let mut pixels = vec![Color32::TRANSPARENT; size * size];
    let inv = 1. / size as f32;
    let aa = 1.0 * inv;
    let rays: Vec<([f32; 2], f32)> = (0..12)
        .map(|i| {
            let angle = i as f32 * (std::f32::consts::TAU / 12.) + 0.14;
            let len = if i % 2 == 0 { 0.88 } else { 0.70 };
            ([angle.cos() * len, angle.sin() * len], 0.085)
        })
        .collect();
    for py in 0..size {
        for px in 0..size {
            let mut cov = 0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((px as f32 + (sx as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let v = ((py as f32 + (sy as f32 + 0.5) * 0.25) * inv) * 2. - 1.;
                    let mut sd = (u * u + v * v).sqrt() - 0.26;
                    for &([ex, ey], half_w) in &rays {
                        sd = sd.min(dist_seg(u, v, 0., 0., ex, ey) - half_w);
                    }
                    cov += (0.5 - sd / aa).clamp(0., 1.);
                }
            }
            let alpha = ((cov / 16.) * 255.).round().clamp(0., 255.) as u8;
            if alpha > 0 {
                pixels[py * size + px] = Color32::from_rgba_unmultiplied(217, 119, 87, alpha);
            }
        }
    }
    ColorImage {
        size: [size, size],
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supersampled_brand_icons_have_clean_coverage_and_open_centers() {
        let codex = raster_codex(32);
        // Central hexagon hole stays transparent while petals are solid.
        assert_eq!(codex.pixels[16 * 32 + 16].a(), 0);
        assert!(codex.pixels.iter().filter(|p| p.a() > 200).count() > 200);

        let agy = raster_antigravity(32);
        // Solid peak upper-center, transparent hollow arch at bottom-center.
        assert!(agy.pixels[8 * 32 + 16].a() > 200);
        assert_eq!(agy.pixels[28 * 32 + 16].a(), 0);

        let claude = raster_claude(32);
        assert!(claude.pixels[16 * 32 + 16].a() > 200);
        assert_eq!(claude.pixels[0].a(), 0);
    }

    #[test]
    fn display_names_resolve_to_brand_ids() {
        assert_eq!(id_for_name("Codex"), Some("codex"));
        assert_eq!(id_for_name("Antigravity"), Some("agy"));
        assert_eq!(id_for_name("Claude"), Some("claude"));
        assert_eq!(id_for_name("Other"), None);
    }
}
