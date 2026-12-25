//! Text shaping and drawing.

use cosmic_text::{
    Attrs, Buffer, Color, Ellipsize, EllipsizeHeightLimit, FontSystem, Metrics, Shaping,
    SwashCache, Weight, Wrap,
};
use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy)]
pub struct Font {
    /// Size in physical pixels.
    pub size: f32,
    pub bold: bool,
}

/// Loading fonts takes a moment, so this is created on first use.
pub struct Text {
    fonts: FontSystem,
    cache: SwashCache,
}

impl Text {
    pub fn new() -> Self {
        Self { fonts: FontSystem::new(), cache: SwashCache::new() }
    }

    /// Wraps text to `width` pixels and at most `lines` lines.
    pub fn layout(&mut self, text: &str, font: Font, width: f32, lines: usize) -> Buffer {
        let mut buffer =
            Buffer::new(&mut self.fonts, Metrics::new(font.size, (font.size * 1.35).round()));
        let weight = if font.bold { Weight::BOLD } else { Weight::NORMAL };
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(lines)));
        buffer.set_size(Some(width), None);
        buffer.set_text(text, &Attrs::new().weight(weight), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    pub fn draw(&mut self, map: &mut Pixmap, buffer: &mut Buffer, x: f32, y: f32, color: u32) {
        let color = Color::rgb((color >> 16) as u8, (color >> 8) as u8, color as u8);
        let (x, y) = (x.round() as i32, y.round() as i32);
        let (width, height) = (map.width() as i32, map.height() as i32);
        let pixels = map.pixels_mut();
        buffer.draw(&mut self.fonts, &mut self.cache, color, |dx, dy, w, h, c| {
            for py in (y + dy)..(y + dy + h as i32) {
                for px in (x + dx)..(x + dx + w as i32) {
                    if (0..width).contains(&px) && (0..height).contains(&py) {
                        blend(&mut pixels[(py * width + px) as usize], c);
                    }
                }
            }
        });
    }
}

/// Width and height of laid-out text.
pub fn extent(buffer: &Buffer) -> (f32, f32) {
    buffer
        .layout_runs()
        .fold((0.0, 0.0), |(w, h): (f32, f32), run| (w.max(run.line_w), h + run.line_height))
}

fn blend(pixel: &mut PremultipliedColorU8, color: Color) {
    let alpha = u32::from(color.a());
    let over = |source: u8, below: u8| {
        ((u32::from(source) * alpha + u32::from(below) * (255 - alpha) + 127) / 255) as u8
    };
    let a = over(255, pixel.alpha());
    let (r, g, b) = (
        over(color.r(), pixel.red()).min(a),
        over(color.g(), pixel.green()).min(a),
        over(color.b(), pixel.blue()).min(a),
    );
    *pixel = PremultipliedColorU8::from_rgba(r, g, b, a).expect("clamped to alpha");
}
