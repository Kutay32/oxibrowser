/// Icon drawing utilities - tiny-skia ile vektörel ikonlar
use crate::types::Color;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

fn make_stroke(width: f32) -> Stroke {
    Stroke {
        width,
        miter_limit: 4.0,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        dash: None,
    }
}

pub fn draw_icon(pixmap: &mut Pixmap, icon: &str, x: f32, y: f32, size: f32, color: Color) {
    let s = size;
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        (color.r * 255.0) as u8,
        (color.g * 255.0) as u8,
        (color.b * 255.0) as u8,
        (color.a * 255.0) as u8,
    );
    let stroke = make_stroke(s * 0.1);

    match icon {
        "back" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.65, y + s * 0.15);
            pb.line_to(x + s * 0.3, y + s * 0.5);
            pb.line_to(x + s * 0.65, y + s * 0.85);
            pb.move_to(x + s * 0.3, y + s * 0.5);
            pb.line_to(x + s * 0.85, y + s * 0.5);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "forward" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.35, y + s * 0.15);
            pb.line_to(x + s * 0.7, y + s * 0.5);
            pb.line_to(x + s * 0.35, y + s * 0.85);
            pb.move_to(x + s * 0.7, y + s * 0.5);
            pb.line_to(x + s * 0.15, y + s * 0.5);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "refresh" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.31;
            let mut pb = PathBuilder::new();
            // Crisp 290-degree clockwise circular arc
            let start_deg: f32 = -30.0;
            let sweep_deg: f32 = 290.0;
            let steps = 20;
            let mut end_x = cx;
            let mut end_y = cy;
            for i in 0..=steps {
                let deg = start_deg + sweep_deg * (i as f32 / steps as f32);
                let rad = deg.to_radians();
                let px = cx + r * rad.cos();
                let py = cy + r * rad.sin();
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
                end_x = px;
                end_y = py;
            }
            // Arrowhead pointing clockwise at the arc end
            pb.move_to(end_x - s * 0.04, end_y - s * 0.14);
            pb.line_to(end_x + s * 0.02, end_y + s * 0.02);
            pb.line_to(end_x + s * 0.15, end_y - s * 0.04);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "close" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.25, y + s * 0.25);
            pb.line_to(x + s * 0.75, y + s * 0.75);
            pb.move_to(x + s * 0.75, y + s * 0.25);
            pb.line_to(x + s * 0.25, y + s * 0.75);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "plus" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.5, y + s * 0.2);
            pb.line_to(x + s * 0.5, y + s * 0.8);
            pb.move_to(x + s * 0.2, y + s * 0.5);
            pb.line_to(x + s * 0.8, y + s * 0.5);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "star" | "star_outline" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let outer_r = s * 0.42;
            let inner_r = s * 0.2;
            let mut pb = PathBuilder::new();
            for i in 0..10 {
                let angle = std::f32::consts::PI / 2.0 + (i as f32) * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { outer_r } else { inner_r };
                let px = cx + r * angle.cos();
                let py = cy - r * angle.sin();
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            if let Some(p) = pb.finish() {
                if icon == "star" {
                    pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                } else {
                    pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        "user" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let mut pb = PathBuilder::new();
            // Head circle
            let hr = s * 0.18;
            let hk = hr * 0.55;
            pb.move_to(cx, cy - s * 0.33);
            pb.quad_to(cx + hk, cy - s * 0.33, cx + hr, cy - s * 0.33 + hk);
            pb.quad_to(cx + hr, cy - s * 0.15, cx + hk, cy - s * 0.15);
            pb.quad_to(cx, cy - s * 0.15, cx - hk, cy - s * 0.15);
            pb.quad_to(cx - hr, cy - s * 0.15, cx - hr, cy - s * 0.33 + hk);
            pb.quad_to(cx - hr, cy - s * 0.33, cx - hk, cy - s * 0.33);
            pb.quad_to(cx, cy - s * 0.33, cx, cy - s * 0.33);
            pb.close();
            // Body
            pb.move_to(cx - s * 0.35, y + s * 0.85);
            pb.line_to(cx - s * 0.35, y + s * 0.6);
            pb.quad_to(cx - s * 0.35, y + s * 0.35, cx, y + s * 0.35);
            pb.quad_to(cx + s * 0.35, y + s * 0.35, cx + s * 0.35, y + s * 0.6);
            pb.line_to(cx + s * 0.35, y + s * 0.85);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        "menu" => {
            let mut pb = PathBuilder::new();
            for i in 0..3 {
                let dy = y + s * (0.25 + i as f32 * 0.25);
                pb.move_to(x + s * 0.2, dy);
                pb.line_to(x + s * 0.8, dy);
            }
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "lock" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.55;
            let mut pb = PathBuilder::new();
            // Lock body
            pb.move_to(cx - s * 0.25, cy);
            pb.line_to(cx - s * 0.25, cy + s * 0.35);
            pb.line_to(cx + s * 0.25, cy + s * 0.35);
            pb.line_to(cx + s * 0.25, cy);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            // Lock shackle
            let mut pb2 = PathBuilder::new();
            pb2.move_to(cx - s * 0.15, cy);
            pb2.line_to(cx - s * 0.15, cy - s * 0.15);
            pb2.quad_to(cx, cy - s * 0.35, cx + s * 0.15, cy - s * 0.15);
            pb2.line_to(cx + s * 0.15, cy);
            if let Some(p) = pb2.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "search" => {
            let cx = x + s * 0.4;
            let cy = y + s * 0.4;
            let r = s * 0.28;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            pb.move_to(cx + r * 0.7, cy + r * 0.7);
            pb.line_to(cx + s * 0.85, cy + s * 0.85);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "download" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.5, y + s * 0.15);
            pb.line_to(x + s * 0.5, y + s * 0.65);
            pb.move_to(x + s * 0.3, y + s * 0.45);
            pb.line_to(x + s * 0.5, y + s * 0.65);
            pb.line_to(x + s * 0.7, y + s * 0.45);
            pb.move_to(x + s * 0.2, y + s * 0.75);
            pb.line_to(x + s * 0.8, y + s * 0.75);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "history" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.35;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            pb.move_to(cx, cy);
            pb.line_to(cx, cy - r * 0.6);
            pb.move_to(cx, cy);
            pb.line_to(cx + r * 0.5, cy);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "bookmark" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.2, y + s * 0.1);
            pb.line_to(x + s * 0.8, y + s * 0.1);
            pb.line_to(x + s * 0.8, y + s * 0.85);
            pb.line_to(x + s * 0.5, y + s * 0.65);
            pb.line_to(x + s * 0.2, y + s * 0.85);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        "globe" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.38;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            pb.move_to(cx - r, cy);
            pb.line_to(cx + r, cy);
            // Vertical ellipse approximation
            let vr = r * 0.5;
            let vk = vr * 0.55;
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + vk, cy - r, cx + vr, cy - r + vk);
            pb.quad_to(cx + vr, cy, cx + vr, cy + r - vk);
            pb.quad_to(cx + vk, cy + r, cx, cy + r);
            pb.quad_to(cx - vk, cy + r, cx - vr, cy + r - vk);
            pb.quad_to(cx - vr, cy, cx - vr, cy - r + vk);
            pb.quad_to(cx - vk, cy - r, cx, cy - r);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "settings" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.24;
            let outer = s * 0.38;
            let thin = make_stroke((s * 0.085).max(1.0));
            let mut pb = PathBuilder::new();
            // Center gear circle
            let k = r * 0.55;
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            // 6 radial ticks
            for i in 0..6 {
                let angle = (i as f32) * std::f32::consts::PI / 3.0;
                let (sin_a, cos_a) = angle.sin_cos();
                pb.move_to(cx + r * cos_a, cy + r * sin_a);
                pb.line_to(cx + outer * cos_a, cy + outer * sin_a);
            }
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_minimize" => {
            let y_mid = (y + s * 0.5).round() + 0.5;
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.25),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Butt,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.05, y_mid);
            pb.line_to(x + s * 0.95, y_mid);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_maximize" => {
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.25),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Square,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            let pad = s * 0.08;
            let mut pb = PathBuilder::new();
            pb.move_to(x + pad, y + pad);
            pb.line_to(x + s - pad, y + pad);
            pb.line_to(x + s - pad, y + s - pad);
            pb.line_to(x + pad, y + s - pad);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_restore" => {
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.2),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Square,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            // Back square (top-right offset)
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.28, y + s * 0.24);
            pb.line_to(x + s * 0.28, y + s * 0.08);
            pb.line_to(x + s * 0.92, y + s * 0.08);
            pb.line_to(x + s * 0.92, y + s * 0.72);
            pb.line_to(x + s * 0.76, y + s * 0.72);
            // Front square
            pb.move_to(x + s * 0.08, y + s * 0.28);
            pb.line_to(x + s * 0.72, y + s * 0.28);
            pb.line_to(x + s * 0.72, y + s * 0.92);
            pb.line_to(x + s * 0.08, y + s * 0.92);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_close" => {
            let thin = make_stroke((s * 0.1).clamp(1.0, 1.25));
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.1, y + s * 0.1);
            pb.line_to(x + s * 0.9, y + s * 0.9);
            pb.move_to(x + s * 0.9, y + s * 0.1);
            pb.line_to(x + s * 0.1, y + s * 0.9);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "key" => {
            let cx = x + s * 0.35;
            let cy = y + s * 0.35;
            let r = s * 0.22;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            pb.move_to(cx + r * 0.7, cy + r * 0.7);
            pb.line_to(x + s * 0.85, y + s * 0.85);
            pb.move_to(x + s * 0.7, y + s * 0.7);
            pb.line_to(x + s * 0.75, y + s * 0.65);
            pb.move_to(x + s * 0.8, y + s * 0.75);
            pb.line_to(x + s * 0.85, y + s * 0.7);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "cookie" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.38;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            // Chips
            let mut fill_paint = Paint::default();
            fill_paint.set_color_rgba8(255, 255, 255, 200);
            for (dx, dy, dr) in &[(0.15, -0.1, 0.06), (-0.12, 0.12, 0.05), (0.1, 0.15, 0.04), (-0.15, -0.08, 0.05)] {
                let mut pb2 = PathBuilder::new();
                let chip_cx = cx + s * dx;
                let chip_cy = cy + s * dy;
                let chip_r = s * dr;
                let chip_k = chip_r * 0.55;
                pb2.move_to(chip_cx, chip_cy - chip_r);
                pb2.quad_to(chip_cx + chip_k, chip_cy - chip_r, chip_cx + chip_r, chip_cy - chip_k);
                pb2.quad_to(chip_cx + chip_r, chip_cy, chip_cx + chip_r, chip_cy + chip_k);
                pb2.quad_to(chip_cx + chip_r, chip_cy + chip_r, chip_cx + chip_k, chip_cy + chip_r);
                pb2.quad_to(chip_cx, chip_cy + chip_r, chip_cx - chip_k, chip_cy + chip_r);
                pb2.quad_to(chip_cx - chip_r, chip_cy + chip_r, chip_cx - chip_r, chip_cy + chip_k);
                pb2.quad_to(chip_cx - chip_r, chip_cy, chip_cx - chip_r, chip_cy - chip_k);
                pb2.quad_to(chip_cx - chip_k, chip_cy - chip_r, chip_cx, chip_cy - chip_r);
                pb2.close();
                if let Some(p) = pb2.finish() {
                    pixmap.fill_path(&p, &fill_paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        "sync" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.3;
            let mut pb = PathBuilder::new();
            // Top arc
            pb.move_to(cx - r * 0.7, cy - r * 0.3);
            pb.quad_to(cx, cy - r * 0.8, cx + r * 0.7, cy - r * 0.3);
            pb.move_to(cx + r * 0.4, cy - r * 0.5);
            pb.line_to(cx + r * 0.7, cy - r * 0.3);
            pb.line_to(cx + r * 0.4, cy - r * 0.1);
            // Bottom arc
            pb.move_to(cx + r * 0.7, cy + r * 0.3);
            pb.quad_to(cx, cy + r * 0.8, cx - r * 0.7, cy + r * 0.3);
            pb.move_to(cx - r * 0.4, cy + r * 0.1);
            pb.line_to(cx - r * 0.7, cy + r * 0.3);
            pb.line_to(cx - r * 0.4, cy + r * 0.5);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "extension" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.2, y + s * 0.2);
            pb.line_to(x + s * 0.8, y + s * 0.2);
            pb.line_to(x + s * 0.8, y + s * 0.8);
            pb.line_to(x + s * 0.2, y + s * 0.8);
            pb.close();
            pb.move_to(x + s * 0.5, y + s * 0.2);
            pb.line_to(x + s * 0.5, y + s * 0.8);
            pb.move_to(x + s * 0.2, y + s * 0.5);
            pb.line_to(x + s * 0.8, y + s * 0.5);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "devtools" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.25, y + s * 0.2);
            pb.line_to(x + s * 0.1, y + s * 0.5);
            pb.line_to(x + s * 0.25, y + s * 0.8);
            pb.move_to(x + s * 0.75, y + s * 0.2);
            pb.line_to(x + s * 0.9, y + s * 0.5);
            pb.line_to(x + s * 0.75, y + s * 0.8);
            pb.move_to(x + s * 0.55, y + s * 0.15);
            pb.line_to(x + s * 0.45, y + s * 0.85);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "incognito" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let lr = s * 0.15;
            let lk = lr * 0.55;
            let mut pb = PathBuilder::new();
            // Left lens
            pb.move_to(cx - s * 0.2, cy - lr);
            pb.quad_to(cx - s * 0.2 + lk, cy - lr, cx - s * 0.2 + lr, cy - lr + lk);
            pb.quad_to(cx - s * 0.2 + lr, cy, cx - s * 0.2 + lr, cy + lr - lk);
            pb.quad_to(cx - s * 0.2 + lk, cy + lr, cx - s * 0.2, cy + lr);
            pb.quad_to(cx - s * 0.2 - lk, cy + lr, cx - s * 0.2 - lr, cy + lr - lk);
            pb.quad_to(cx - s * 0.2 - lr, cy, cx - s * 0.2 - lr, cy - lr + lk);
            pb.quad_to(cx - s * 0.2 - lk, cy - lr, cx - s * 0.2, cy - lr);
            pb.close();
            // Right lens
            pb.move_to(cx + s * 0.2, cy - lr);
            pb.quad_to(cx + s * 0.2 + lk, cy - lr, cx + s * 0.2 + lr, cy - lr + lk);
            pb.quad_to(cx + s * 0.2 + lr, cy, cx + s * 0.2 + lr, cy + lr - lk);
            pb.quad_to(cx + s * 0.2 + lk, cy + lr, cx + s * 0.2, cy + lr);
            pb.quad_to(cx + s * 0.2 - lk, cy + lr, cx + s * 0.2 - lr, cy + lr - lk);
            pb.quad_to(cx + s * 0.2 - lr, cy, cx + s * 0.2 - lr, cy - lr + lk);
            pb.quad_to(cx + s * 0.2 - lk, cy - lr, cx + s * 0.2, cy - lr);
            pb.close();
            // Bridge
            pb.move_to(cx - s * 0.05, cy - lr);
            pb.line_to(cx + s * 0.05, cy - lr);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        _ => {
            crate::render::draw_ui_text(pixmap, icon, x, y, size, size * 0.8, color, crate::types::TextAlign::Center);
        }
    }
}

/// Helper to append a rounded rectangle path into a `PathBuilder`.
fn push_rounded_rect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w * 0.5).min(h * 0.5);
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
}

/// Renders the OxiBrowser application icon as straight (unpremultiplied) RGBA bytes.
/// Uses a rounded blue-teal gradient badge with a subtle inner highlight and a crisp white "O" ring.
pub fn create_app_icon_rgba(size: u32) -> Vec<u8> {
    if size == 0 {
        return Vec::new();
    }
    let Some(mut pixmap) = Pixmap::new(size, size) else {
        return vec![0u8; (size as usize) * (size as usize) * 4];
    };

    let s = size as f32;
    let margin = s * 0.06;
    let badge_w = s - margin * 2.0;
    let corner_r = s * 0.22;

    // 1. Rounded badge with blue -> teal linear gradient fill
    let mut bg_pb = PathBuilder::new();
    push_rounded_rect(&mut bg_pb, margin, margin, badge_w, badge_w, corner_r);
    if let Some(bg_path) = bg_pb.finish() {
        let mut grad_paint = Paint::default();
        grad_paint.anti_alias = true;
        let shader = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, margin),
            tiny_skia::Point::from_xy(s, s - margin),
            vec![
                tiny_skia::GradientStop::new(0.0, tiny_skia::Color::from_rgba8(30, 100, 200, 255)),
                tiny_skia::GradientStop::new(0.55, tiny_skia::Color::from_rgba8(20, 148, 178, 255)),
                tiny_skia::GradientStop::new(1.0, tiny_skia::Color::from_rgba8(15, 118, 110, 255)),
            ],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(sh) = shader {
            grad_paint.shader = sh;
        } else {
            grad_paint.set_color_rgba8(15, 118, 110, 255);
        }
        pixmap.fill_path(&bg_path, &grad_paint, FillRule::Winding, Transform::identity(), None);
    }

    // 2. Subtle inner rounded overlay (matches scripts/generate_icons.py motif)
    let inner_margin = s * 0.14;
    let inner_w = s - inner_margin * 2.0;
    let mut inner_pb = PathBuilder::new();
    push_rounded_rect(&mut inner_pb, inner_margin, inner_margin, inner_w, inner_w, s * 0.16);
    if let Some(inner_path) = inner_pb.finish() {
        let mut overlay_paint = Paint::default();
        overlay_paint.anti_alias = true;
        overlay_paint.set_color_rgba8(255, 255, 255, 38);
        pixmap.fill_path(&inner_path, &overlay_paint, FillRule::Winding, Transform::identity(), None);
    }

    // 3. Crisp white "O" ring
    let cx = s * 0.5;
    let cy = s * 0.5;
    let ring_r = s * 0.24;
    if let Some(ring_path) = PathBuilder::from_circle(cx, cy, ring_r) {
        let mut ring_paint = Paint::default();
        ring_paint.anti_alias = true;
        ring_paint.set_color_rgba8(255, 255, 255, 240);
        let ring_stroke = make_stroke((s * 0.085).max(1.5));
        pixmap.stroke_path(&ring_path, &ring_paint, &ring_stroke, Transform::identity(), None);
    }

    // Convert tiny-skia premultiplied RGBA -> straight RGBA for winit::window::Icon
    let src = pixmap.data();
    let mut out = Vec::with_capacity(src.len());
    for px in src.chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            let af = a as f32 / 255.0;
            let r = ((px[0] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            let g = ((px[1] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            let b = ((px[2] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_non_transparent(pixmap: &Pixmap) -> usize {
        pixmap
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0)
            .count()
    }

    #[test]
    fn app_icon_rgba_has_expected_size_and_opaque_pixels() {
        let rgba = create_app_icon_rgba(64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let opaque_count = rgba.chunks_exact(4).filter(|px| px[3] == 255).count();
        assert!(
            opaque_count > 1000,
            "expected substantial opaque pixels in 64x64 app icon, got {opaque_count}"
        );
        // Center pixel sits inside the rounded badge
        let center_idx = (32 * 64 + 32) * 4;
        assert_eq!(rgba[center_idx + 3], 255);
    }

    #[test]
    fn all_vector_icons_draw_non_transparent_pixels() {
        let names = [
            "back",
            "forward",
            "refresh",
            "close",
            "plus",
            "star",
            "star_outline",
            "user",
            "menu",
            "lock",
            "search",
            "download",
            "history",
            "bookmark",
            "globe",
            "settings",
            "key",
            "cookie",
            "sync",
            "extension",
            "devtools",
            "incognito",
            "win_minimize",
            "win_maximize",
            "win_restore",
            "win_close",
        ];
        let color = Color::from_f32(0.1, 0.2, 0.3, 1.0);
        for name in names {
            let mut pixmap = Pixmap::new(32, 32).expect("32x32 pixmap");
            draw_icon(&mut pixmap, name, 4.0, 4.0, 24.0, color);
            let drawn = count_non_transparent(&pixmap);
            assert!(
                drawn > 0,
                "icon '{name}' drew zero non-transparent pixels on 32x32 pixmap"
            );
        }
    }

    #[test]
    fn windows_app_icon_ico_exists_and_has_valid_header() {
        let ico_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("AppIcon.ico");
        let bytes = std::fs::read(&ico_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));
        assert!(
            bytes.len() >= 4,
            "AppIcon.ico is unexpectedly small ({} bytes)",
            bytes.len()
        );
        assert_eq!(
            &bytes[0..4],
            &[0x00, 0x00, 0x01, 0x00],
            "AppIcon.ico missing valid ICO header"
        );
    }

    #[test]
    fn refresh_and_lock_icons_render_colored_strokes() {
        let teal = Color::from_f32(0.06, 0.46, 0.43, 1.0);

        let mut refresh_pm = Pixmap::new(32, 32).expect("32x32 pixmap");
        draw_icon(&mut refresh_pm, "refresh", 4.0, 4.0, 24.0, teal);
        let refresh_colored = refresh_pm
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0 && px[1] > px[0])
            .count();
        assert!(
            refresh_colored > 15,
            "expected colored strokes for 'refresh' icon, got {refresh_colored}"
        );

        let mut lock_pm = Pixmap::new(32, 32).expect("32x32 pixmap");
        draw_icon(&mut lock_pm, "lock", 4.0, 4.0, 24.0, teal);
        let lock_colored = lock_pm
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0 && px[1] > px[0])
            .count();
        assert!(
            lock_colored > 15,
            "expected colored strokes/fill for 'lock' icon, got {lock_colored}"
        );
    }
}
