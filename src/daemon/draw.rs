//! Shapes shared by the bubble, the menu and the hearts.

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

pub const INK: u32 = 0x4a3f5c;
pub const MUTED: u32 = 0x857a99;
pub const PAPER: u32 = 0xfffdfa;
pub const HOVER: u32 = 0xf0eaff;
pub const LINE: u32 = 0xe6dff2;
pub const ACCENT: u32 = 0x6c5ce7;
pub const HEART: u32 = 0xff6f9c;

fn paint(hex: u32, alpha: f32) -> Paint<'static> {
    let mut color = Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255);
    color.set_alpha(alpha.clamp(0.0, 1.0));
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(color);
    paint
}

pub fn fill(map: &mut Pixmap, path: &Path, hex: u32, alpha: f32) {
    let at = Transform::identity();
    map.fill_path(path, &paint(hex, alpha), FillRule::Winding, at, None);
}

pub fn stroke(map: &mut Pixmap, path: &Path, hex: u32, width: f32) {
    let stroke =
        Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    map.stroke_path(path, &paint(hex, 1.0), &stroke, Transform::identity(), None);
}

/// A rounded rectangle, optionally with a tail at `x` pointing down or up.
pub fn balloon(rect: Rect, radius: f32, tail: Option<(f32, f32, bool)>) -> Path {
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    // Control point distance that makes a cubic look like a quarter circle.
    let k = radius * 0.448;
    let mut p = PathBuilder::new();
    p.move_to(l + radius, t);
    if let Some((x, size, false)) = tail {
        p.line_to(x - size, t);
        p.quad_to(x - size * 0.2, t - size * 0.3, x, t - size);
        p.quad_to(x + size * 0.2, t - size * 0.3, x + size, t);
    }
    p.line_to(r - radius, t);
    p.cubic_to(r - k, t, r, t + k, r, t + radius);
    p.line_to(r, b - radius);
    p.cubic_to(r, b - k, r - k, b, r - radius, b);
    if let Some((x, size, true)) = tail {
        p.line_to(x + size, b);
        p.quad_to(x + size * 0.2, b + size * 0.3, x, b + size);
        p.quad_to(x - size * 0.2, b + size * 0.3, x - size, b);
    }
    p.line_to(l + radius, b);
    p.cubic_to(l + k, b, l, b - k, l, b - radius);
    p.line_to(l, t + radius);
    p.cubic_to(l, t + k, l + k, t, l + radius, t);
    p.close();
    p.finish().expect("a rounded rectangle is a valid path")
}

pub fn heart(x: f32, y: f32, size: f32) -> Path {
    let s = size;
    let mut p = PathBuilder::new();
    p.move_to(x, y + s * 0.9);
    p.cubic_to(x - s * 1.5, y - s * 0.1, x - s * 0.7, y - s * 1.1, x, y - s * 0.35);
    p.cubic_to(x + s * 0.7, y - s * 1.1, x + s * 1.5, y - s * 0.1, x, y + s * 0.9);
    p.close();
    p.finish().expect("a heart is a valid path")
}

pub fn dot(x: f32, y: f32, radius: f32) -> Path {
    PathBuilder::from_circle(x, y, radius).expect("radius is positive")
}

pub fn check(x: f32, y: f32, size: f32) -> Path {
    let mut p = PathBuilder::new();
    p.move_to(x, y + size * 0.55);
    p.line_to(x + size * 0.38, y + size * 0.9);
    p.line_to(x + size, y + size * 0.15);
    p.finish().expect("a check mark is a valid path")
}
