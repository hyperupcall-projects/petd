//! Draws Pip, the built-in pet, as a Codex-format sprite sheet.
//!
//! Run `cargo run --example draw_pip` to regenerate `assets/pip.webp`.

use std::f32::consts::{PI, TAU};

use image::codecs::webp::WebPEncoder;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke, Transform,
};

// Kept in step with `petd::anim`; this example cannot use the library because
// the library embeds the file it produces.
const CELL_W: u32 = 192;
const CELL_H: u32 = 208;
const FRAMES: [usize; 9] = [6, 8, 8, 4, 5, 8, 6, 6, 6];

const OUTLINE: u32 = 0x4a3f5c;
const FUR: u32 = 0xf4efff;
const SHADE: u32 = 0xd9cef5;
const EAR: u32 = 0xffb8cf;
const CHEEK: u32 = 0xffa9c4;
const SCARF: u32 = 0x6c8cff;
const SCARF_DARK: u32 = 0x4f6be0;

#[derive(Clone, Copy, PartialEq)]
enum Eyes {
    Open,
    Blink,
    Happy,
    Sad,
    Down,
    Up,
}

#[derive(Clone, Copy, PartialEq)]
enum Mouth {
    Cat,
    Open,
    Frown,
    Small,
}

struct Pose {
    /// Lift from the ground.
    lift: f32,
    /// Vertical stretch; width is compensated so the volume looks constant.
    stretch: f32,
    lean: f32,
    /// Where the face looks: -1 left, 1 right.
    look: f32,
    eyes: Eyes,
    mouth: Mouth,
    /// Paw offsets relative to rest, (x, y).
    left_paw: (f32, f32),
    right_paw: (f32, f32),
    /// Foot offsets relative to rest.
    left_foot: (f32, f32),
    right_foot: (f32, f32),
    tail: f32,
    ears: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            lift: 0.0,
            stretch: 1.0,
            lean: 0.0,
            look: 0.0,
            eyes: Eyes::Open,
            mouth: Mouth::Cat,
            left_paw: (0.0, 0.0),
            right_paw: (0.0, 0.0),
            left_foot: (0.0, 0.0),
            right_foot: (0.0, 0.0),
            tail: 0.0,
            ears: 0.0,
        }
    }
}

fn rgb(hex: u32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(color);
    paint
}

struct Brush<'a> {
    map: &'a mut Pixmap,
    at: Transform,
}

impl Brush<'_> {
    fn fill(&mut self, path: &Path, hex: u32) {
        self.map.fill_path(path, &paint(rgb(hex)), FillRule::Winding, self.at, None);
    }

    fn fill_alpha(&mut self, path: &Path, hex: u32, alpha: f32) {
        let mut color = rgb(hex);
        color.set_alpha(alpha);
        self.map.fill_path(path, &paint(color), FillRule::Winding, self.at, None);
    }

    fn line(&mut self, path: &Path, hex: u32, width: f32) {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        self.map.stroke_path(path, &paint(rgb(hex)), &stroke, self.at, None);
    }

    fn shape(&mut self, path: &Path, hex: u32) {
        self.line(path, OUTLINE, 7.0);
        self.fill(path, hex);
    }
}

fn oval(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
    PathBuilder::from_oval(tiny_skia::Rect::from_ltrb(cx - rx, cy - ry, cx + rx, cy + ry).unwrap())
        .unwrap()
}

fn curve(points: impl FnOnce(&mut PathBuilder)) -> Path {
    let mut builder = PathBuilder::new();
    points(&mut builder);
    builder.finish().unwrap()
}

/// The body: a dome that is flatter at the bottom.
fn body() -> Path {
    curve(|p| {
        p.move_to(0.0, -98.0);
        p.cubic_to(42.0, -98.0, 62.0, -68.0, 62.0, -40.0);
        p.cubic_to(62.0, -14.0, 44.0, -4.0, 0.0, -4.0);
        p.cubic_to(-44.0, -4.0, -62.0, -14.0, -62.0, -40.0);
        p.cubic_to(-62.0, -68.0, -42.0, -98.0, 0.0, -98.0);
        p.close();
    })
}

fn ear(side: f32, tilt: f32, inset: f32) -> Path {
    curve(|p| {
        let tip = (side * (46.0 + tilt * 8.0), -122.0 + inset * 1.5 + tilt * 14.0);
        p.move_to(side * (16.0 + inset), -92.0);
        p.quad_to(side * (30.0 + inset * 0.3), -118.0 + inset, tip.0, tip.1);
        p.quad_to(side * (58.0 - inset * 0.6), -100.0, side * (54.0 - inset), -72.0);
        p.close();
    })
}

fn draw_pet(map: &mut Pixmap, pose: &Pose) {
    let ground = 196.0;
    let shadow = 1.0 - (pose.lift / 90.0).min(0.6);
    Brush { map, at: Transform::from_translate(96.0, ground) }.fill_alpha(
        &oval(0.0, 1.0, 48.0 * shadow, 6.0 * shadow),
        OUTLINE,
        0.18 * shadow,
    );

    let base = Transform::from_translate(96.0, ground - pose.lift);
    // Feet stay put while the body squashes.
    let mut brush = Brush { map, at: base };
    for (side, foot) in [(-1.0, pose.left_foot), (1.0, pose.right_foot)] {
        brush.shape(&oval(side * 24.0 + foot.0, -6.0 + foot.1, 15.0, 9.0), FUR);
    }

    let squash = 1.0 / pose.stretch.sqrt();
    brush.at = base.pre_concat(
        Transform::from_rotate(pose.lean).pre_concat(Transform::from_scale(squash, pose.stretch)),
    );

    // Tail, behind the body, on the side away from where the pet looks.
    let tail_side = if pose.look > 0.0 { -1.0 } else { 1.0 };
    let tail = curve(|p| {
        p.move_to(tail_side * 48.0, -20.0);
        p.cubic_to(
            tail_side * 84.0,
            -14.0,
            tail_side * (86.0 + pose.tail * 6.0),
            -48.0 - pose.tail * 8.0,
            tail_side * (70.0 + pose.tail * 12.0),
            -62.0 - pose.tail * 6.0,
        );
    });
    brush.line(&tail, OUTLINE, 23.0);
    brush.line(&tail, FUR, 16.0);

    for side in [-1.0, 1.0] {
        brush.shape(&ear(side, pose.ears, 0.0), FUR);
        brush.fill(&ear(side, pose.ears, 9.0), EAR);
    }

    brush.shape(&body(), FUR);
    // Soft shading along the bottom.
    let shade = curve(|p| {
        p.move_to(-60.0, -34.0);
        p.cubic_to(-40.0, -14.0, 40.0, -14.0, 60.0, -34.0);
        p.cubic_to(58.0, -13.0, 42.0, -5.0, 0.0, -5.0);
        p.cubic_to(-42.0, -5.0, -58.0, -13.0, -60.0, -34.0);
        p.close();
    });
    brush.fill(&shade, SHADE);

    // Scarf.
    let scarf = curve(|p| {
        p.move_to(-60.0, -46.0);
        p.cubic_to(-36.0, -29.0, 36.0, -29.0, 60.0, -46.0);
        p.line_to(61.0, -33.0);
        p.cubic_to(38.0, -15.0, -38.0, -15.0, -61.0, -33.0);
        p.close();
    });
    brush.line(&scarf, OUTLINE, 5.0);
    brush.fill(&scarf, SCARF);
    let knot = curve(|p| {
        p.move_to(26.0, -28.0);
        p.line_to(42.0, -32.0);
        p.line_to(46.0 + pose.tail * 2.0, -9.0);
        p.line_to(31.0 + pose.tail * 2.0, -7.0);
        p.close();
    });
    brush.line(&knot, OUTLINE, 5.0);
    brush.fill(&knot, SCARF_DARK);

    face(&mut brush, pose);

    for (side, paw) in [(-1.0, pose.left_paw), (1.0, pose.right_paw)] {
        brush.shape(&oval(side * 48.0 + paw.0, -30.0 + paw.1, 11.0, 13.0), FUR);
    }
}

fn face(brush: &mut Brush, pose: &Pose) {
    let shift = pose.look * 14.0;
    let y = -66.0;
    for side in [-1.0, 1.0] {
        let x = side * 23.0 + shift;
        brush.fill_alpha(&oval(side * 38.0 + shift * 0.8, y + 13.0, 9.0, 5.5), CHEEK, 0.85);
        match pose.eyes {
            Eyes::Open | Eyes::Down | Eyes::Up => {
                let dy = match pose.eyes {
                    Eyes::Down => 4.0,
                    Eyes::Up => -4.0,
                    _ => 0.0,
                };
                brush.fill(&oval(x, y + dy, 7.0, 9.0), OUTLINE);
                brush.fill(&oval(x + 2.2, y - 3.4 + dy, 2.8, 3.2), 0xffffff);
                brush.fill(&oval(x - 2.4, y + 3.4 + dy, 1.5, 1.6), 0xffffff);
            }
            Eyes::Blink => {
                brush.line(
                    &curve(|p| {
                        p.move_to(x - 7.0, y + 2.0);
                        p.quad_to(x, y + 6.0, x + 7.0, y + 2.0);
                    }),
                    OUTLINE,
                    4.0,
                );
            }
            Eyes::Happy => {
                brush.line(
                    &curve(|p| {
                        p.move_to(x - 8.0, y + 4.0);
                        p.quad_to(x, y - 9.0, x + 8.0, y + 4.0);
                    }),
                    OUTLINE,
                    4.5,
                );
            }
            Eyes::Sad => {
                brush.fill(&oval(x, y + 3.0, 6.0, 7.0), OUTLINE);
                brush.fill(&oval(x + 1.8, y + 0.6, 2.4, 2.6), 0xffffff);
                brush.line(
                    &curve(|p| {
                        p.move_to(x - side * 8.0, y - 13.0);
                        p.line_to(x + side * 7.0, y - 8.0);
                    }),
                    OUTLINE,
                    3.5,
                );
            }
        }
    }
    let (x, y) = (shift, y + 12.0);
    match pose.mouth {
        Mouth::Cat => brush.line(
            &curve(|p| {
                p.move_to(x - 8.0, y);
                p.quad_to(x - 4.0, y + 6.0, x, y);
                p.quad_to(x + 4.0, y + 6.0, x + 8.0, y);
            }),
            OUTLINE,
            3.2,
        ),
        Mouth::Open => {
            let mouth = curve(|p| {
                p.move_to(x - 8.0, y - 1.0);
                p.line_to(x + 8.0, y - 1.0);
                p.quad_to(x + 7.0, y + 11.0, x, y + 11.0);
                p.quad_to(x - 7.0, y + 11.0, x - 8.0, y - 1.0);
                p.close();
            });
            brush.line(&mouth, OUTLINE, 3.0);
            brush.fill(&mouth, 0xff7f9f);
        }
        Mouth::Frown => brush.line(
            &curve(|p| {
                p.move_to(x - 7.0, y + 5.0);
                p.quad_to(x, y - 3.0, x + 7.0, y + 5.0);
            }),
            OUTLINE,
            3.2,
        ),
        Mouth::Small => brush.line(
            &curve(|p| {
                p.move_to(x - 3.5, y + 2.0);
                p.line_to(x + 3.5, y + 2.0);
            }),
            OUTLINE,
            3.2,
        ),
    }
}

fn sparkle(brush: &mut Brush, x: f32, y: f32, r: f32, hex: u32) {
    let star = curve(|p| {
        p.move_to(x, y - r);
        p.quad_to(x, y, x + r, y);
        p.quad_to(x, y, x, y + r);
        p.quad_to(x, y, x - r, y);
        p.quad_to(x, y, x, y - r);
        p.close();
    });
    brush.line(&star, OUTLINE, 3.0);
    brush.fill(&star, hex);
}

fn draw(row: usize, i: usize, map: &mut Pixmap) {
    let t = i as f32 / FRAMES[row] as f32;
    let wave = (t * TAU).sin();
    let overlay = |map: &mut Pixmap, f: &dyn Fn(&mut Brush)| {
        f(&mut Brush { map, at: Transform::from_translate(96.0, 196.0) });
    };
    match row {
        // Idle: breathe, and blink once per loop.
        0 => draw_pet(
            map,
            &Pose {
                stretch: 1.0 + 0.022 * wave,
                tail: wave * 0.6,
                eyes: if i == 2 { Eyes::Blink } else { Eyes::Open },
                ..Pose::default()
            },
        ),
        // Running right and left.
        1 | 2 => {
            let side = if row == 1 { 1.0 } else { -1.0 };
            let step = (t * TAU * 2.0).sin();
            let hop = (t * TAU * 2.0).cos().abs();
            draw_pet(
                map,
                &Pose {
                    lift: hop * 9.0,
                    stretch: 0.96 + hop * 0.07,
                    lean: side * 7.0,
                    look: side,
                    mouth: Mouth::Open,
                    left_foot: (step * 14.0, -(step.max(0.0)) * 5.0),
                    right_foot: (-step * 14.0, -((-step).max(0.0)) * 5.0),
                    left_paw: (-step * 7.0, step * 5.0),
                    right_paw: (step * 7.0, -step * 5.0),
                    tail: step,
                    ears: 0.35 * hop,
                    ..Pose::default()
                },
            );
        }
        // Waving.
        3 => {
            let swing = [0.0, 9.0, -5.0, 9.0][i];
            draw_pet(
                map,
                &Pose {
                    lean: -3.0,
                    eyes: Eyes::Happy,
                    mouth: Mouth::Open,
                    right_paw: (13.0 + swing, -52.0 + swing.abs() * 0.4),
                    tail: if i.is_multiple_of(2) { 0.8 } else { -0.4 },
                    ..Pose::default()
                },
            );
        }
        // Jumping: crouch, launch, peak, fall, settle.
        4 => {
            let (lift, stretch) =
                [(0.0, 0.84), (24.0, 1.1), (46.0, 1.03), (22.0, 1.07), (0.0, 0.9)][i];
            let up = lift / 46.0;
            draw_pet(
                map,
                &Pose {
                    lift,
                    stretch,
                    eyes: if i == 0 { Eyes::Blink } else { Eyes::Happy },
                    mouth: if i == 0 { Mouth::Cat } else { Mouth::Open },
                    left_paw: (-6.0 * up, -38.0 * up),
                    right_paw: (6.0 * up, -38.0 * up),
                    left_foot: (-3.0 * up, 5.0 * up),
                    right_foot: (3.0 * up, 5.0 * up),
                    tail: up,
                    ears: 0.5 * (1.0 - up),
                    ..Pose::default()
                },
            );
        }
        // Failed: droop, with a tear.
        5 => {
            draw_pet(
                map,
                &Pose {
                    stretch: 0.9 + 0.012 * wave,
                    lean: 1.5 * wave,
                    eyes: Eyes::Sad,
                    mouth: Mouth::Frown,
                    ears: 1.5,
                    tail: -1.4,
                    ..Pose::default()
                },
            );
            overlay(map, &|b| {
                let y = -48.0 + t * 30.0;
                let drop = curve(|p| {
                    p.move_to(34.0, y - 8.0);
                    p.quad_to(42.0, y + 3.0, 34.0, y + 5.0);
                    p.quad_to(26.0, y + 3.0, 34.0, y - 8.0);
                    p.close();
                });
                b.fill_alpha(&drop, 0x59b8ff, 1.0 - t * 0.8);
            });
        }
        // Waiting: looks up expectantly, paw raised, question mark bobbing.
        6 => {
            draw_pet(
                map,
                &Pose {
                    lean: 4.0 * wave,
                    stretch: 1.02,
                    eyes: if i == 4 { Eyes::Blink } else { Eyes::Up },
                    mouth: Mouth::Small,
                    left_paw: (-4.0, -34.0 + 3.0 * wave),
                    tail: wave,
                    ..Pose::default()
                },
            );
            overlay(map, &|b| {
                let y = -160.0 - 4.0 * wave;
                let mark = curve(|p| {
                    p.move_to(-9.0, y);
                    p.cubic_to(-9.0, y - 16.0, 12.0, y - 15.0, 10.0, y - 1.0);
                    p.cubic_to(9.0, y + 7.0, 0.0, y + 6.0, 0.0, y + 15.0);
                });
                b.line(&mark, OUTLINE, 11.0);
                b.line(&mark, 0xffc94d, 6.0);
                b.shape(&oval(0.0, y + 26.0, 1.6, 1.6), 0xffc94d);
                b.fill(&oval(0.0, y + 26.0, 3.2, 3.2), 0xffc94d);
            });
        }
        // Working: typing on a tiny laptop.
        7 => {
            let tap = if i.is_multiple_of(2) { 5.0 } else { -3.0 };
            draw_pet(
                map,
                &Pose {
                    stretch: 0.98 + 0.012 * wave,
                    eyes: Eyes::Down,
                    mouth: Mouth::Small,
                    left_paw: (18.0, 6.0 + tap),
                    right_paw: (-18.0, 6.0 - tap),
                    tail: wave * 0.7,
                    ..Pose::default()
                },
            );
            overlay(map, &|b| {
                let lid = curve(|p| {
                    p.move_to(-33.0, -30.0);
                    p.line_to(33.0, -30.0);
                    p.line_to(37.0, 4.0);
                    p.line_to(-37.0, 4.0);
                    p.close();
                });
                b.shape(&lid, 0x8d86a8);
                let heart = [0xffffff, 0xffd9e6][i % 2];
                b.fill(&oval(-3.0, -15.0, 4.0, 4.0), heart);
                b.fill(&oval(3.0, -15.0, 4.0, 4.0), heart);
                b.fill(
                    &curve(|p| {
                        p.move_to(-6.8, -13.6);
                        p.line_to(6.8, -13.6);
                        p.line_to(0.0, -5.5);
                        p.close();
                    }),
                    heart,
                );
            });
            // Paws on top of the lid's edge.
            overlay(map, &|b| {
                b.shape(&oval(-30.0, -28.0 + tap * 0.6, 9.0, 8.0), FUR);
                b.shape(&oval(30.0, -28.0 - tap * 0.6, 9.0, 8.0), FUR);
            });
        }
        // Review: proud of the result, sparkles twinkling.
        _ => {
            draw_pet(
                map,
                &Pose {
                    lean: 3.0 * wave,
                    stretch: 1.0 + 0.02 * (t * TAU * 2.0).sin(),
                    eyes: Eyes::Happy,
                    left_paw: (12.0, -8.0),
                    right_paw: (-12.0, -8.0),
                    tail: wave,
                    ..Pose::default()
                },
            );
            overlay(map, &|b| {
                for (k, (x, y)) in
                    [(-66.0, -112.0), (68.0, -124.0), (-4.0, -150.0)].into_iter().enumerate()
                {
                    let glow = ((t + k as f32 / 3.0) * PI).sin().abs();
                    if glow > 0.25 {
                        sparkle(b, x, y, 13.0 * glow, 0xffe07a);
                    }
                }
            });
        }
    }
}

fn main() {
    let mut sheet = Pixmap::new(CELL_W * 8, CELL_H * 9).unwrap();
    for (row, &count) in FRAMES.iter().enumerate() {
        for i in 0..count {
            let mut cell = Pixmap::new(CELL_W, CELL_H).unwrap();
            draw(row, i, &mut cell);
            sheet.draw_pixmap(
                (i as u32 * CELL_W) as i32,
                (row as u32 * CELL_H) as i32,
                cell.as_ref(),
                &tiny_skia::PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
    }
    let mut pixels = Vec::with_capacity(sheet.data().len());
    for pixel in sheet.pixels() {
        let c = pixel.demultiply();
        pixels.extend([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let file = std::fs::File::create("assets/pip.webp").unwrap();
    WebPEncoder::new_lossless(file)
        .encode(&pixels, sheet.width(), sheet.height(), image::ExtendedColorType::Rgba8)
        .unwrap();
}
