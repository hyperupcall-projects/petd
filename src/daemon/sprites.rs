//! Sprite frames, scaled to exactly the pixels they will cover.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use image::{RgbaImage, imageops};
use tiny_skia::{IntSize, Pixmap};

use crate::{
    anim::{Anim, CELL_H, CELL_W, Emotion},
    pets,
};

/// Side of a hit-test block, in native sprite pixels.
const BLOCK: u32 = 8;

pub struct Sprites {
    pub name: String,
    clips: HashMap<Anim, Vec<(RgbaImage, u32)>>,
    emotions: BTreeMap<Emotion, Anim>,
    scaled: HashMap<(Anim, usize), Pixmap>,
    scaled_size: (u32, u32),
}

impl Sprites {
    pub fn load(id: &str) -> Result<Self> {
        let (manifest, sheet) = pets::load(id)?;
        let mut clips = HashMap::new();
        for anim in Anim::ALL {
            let mut frames = pets::frames(&sheet, &manifest.layout, anim);
            frames.iter_mut().for_each(|(frame, _)| premultiply(frame));
            if !frames.is_empty() {
                clips.insert(anim, frames);
            }
        }
        anyhow::ensure!(clips.contains_key(&Anim::Idle), "pet {id:?} has no idle animation");
        let emotions = Emotion::ALL
            .into_iter()
            .filter_map(|emotion| {
                manifest.layout.emotion_animation(emotion).map(|anim| (emotion, anim))
            })
            .filter(|(_, anim)| clips.contains_key(anim))
            .collect();
        Ok(Self {
            name: manifest.name,
            clips,
            emotions,
            scaled: HashMap::new(),
            scaled_size: (0, 0),
        })
    }

    pub fn emotion_animation(&self, emotion: Emotion) -> Option<Anim> {
        self.emotions.get(&emotion).copied()
    }

    /// Falls back to idle for animations this pet does not have.
    pub fn resolve(&self, anim: Anim) -> Anim {
        if self.clips.contains_key(&anim) { anim } else { Anim::Idle }
    }

    pub fn frame_count(&self, anim: Anim) -> usize {
        self.clips[&self.resolve(anim)].len()
    }

    pub fn duration_ms(&self, anim: Anim, index: usize) -> u32 {
        self.clips[&self.resolve(anim)][index].1
    }

    pub fn frame(&mut self, anim: Anim, index: usize, width: u32, height: u32) -> &Pixmap {
        let anim = self.resolve(anim);
        if self.scaled_size != (width, height) {
            self.scaled.clear();
            self.scaled_size = (width, height);
        }
        let source = &self.clips[&anim][index].0;
        self.scaled.entry((anim, index)).or_insert_with(|| scale(source, width, height))
    }

    /// Rectangles (x, y, w, h) covering the artwork of an animation, in
    /// fractions of the cell. Used so that clicks next to the pet pass through.
    pub fn mask(&self, anim: Anim) -> Vec<(f32, f32, f32, f32)> {
        let frames = &self.clips[&self.resolve(anim)];
        let (columns, rows) = (CELL_W / BLOCK, CELL_H / BLOCK);
        let covered = |column: u32, row: u32| {
            frames.iter().any(|(frame, _)| {
                (0..BLOCK * BLOCK).step_by(3).any(|i| {
                    let (x, y) = (column * BLOCK + i % BLOCK, row * BLOCK + i / BLOCK);
                    frame.get_pixel(x, y)[3] > 40
                })
            })
        };
        let mut rects = Vec::new();
        for row in 0..rows {
            let mut start = None;
            for column in 0..=columns {
                let filled = column < columns && covered(column, row);
                match (filled, start) {
                    (true, None) => start = Some(column),
                    (false, Some(from)) => {
                        rects.push((
                            from as f32 / columns as f32,
                            row as f32 / rows as f32,
                            (column - from) as f32 / columns as f32,
                            1.0 / rows as f32,
                        ));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        rects
    }

    /// How far down the cell the artwork starts, so bubbles sit close to it.
    pub fn top(&self, anim: Anim) -> f32 {
        self.mask(anim).iter().map(|(_, y, _, _)| *y).fold(0.9, f32::min)
    }

    /// A square icon of the idle pose, as straight RGBA.
    pub fn icon(&self, size: u32) -> RgbaImage {
        let mut frame = self.clips[&Anim::Idle][0].0.clone();
        for pixel in frame.pixels_mut() {
            let a = u32::from(pixel[3]).max(1);
            for c in 0..3 {
                pixel[c] = (u32::from(pixel[c]) * 255 / a).min(255) as u8;
            }
        }
        let (mut left, mut top, mut right, mut bottom) = (CELL_W, CELL_H, 0, 0);
        for (x, y, pixel) in frame.enumerate_pixels() {
            if pixel[3] > 40 {
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
            }
        }
        let (w, h) = (right - left, bottom - top);
        let art = imageops::crop_imm(&frame, left, top, w, h).to_image();
        let side = w.max(h);
        let mut square = RgbaImage::new(side, side);
        imageops::replace(&mut square, &art, ((side - w) / 2).into(), ((side - h) / 2).into());
        imageops::resize(&square, size, size, imageops::FilterType::Triangle)
    }
}

fn premultiply(image: &mut RgbaImage) {
    for pixel in image.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in 0..3 {
            pixel[c] = ((u32::from(pixel[c]) * a + 127) / 255) as u8;
        }
    }
}

fn scale(source: &RgbaImage, width: u32, height: u32) -> Pixmap {
    let mut image = if source.dimensions() == (width, height) {
        source.clone()
    } else {
        imageops::resize(source, width, height, imageops::FilterType::CatmullRom)
    };
    // The filter can overshoot; colour must never exceed alpha.
    for pixel in image.pixels_mut() {
        let a = pixel[3];
        for c in 0..3 {
            pixel[c] = pixel[c].min(a);
        }
    }
    let size = IntSize::from_wh(width, height).expect("sprite size is not zero");
    Pixmap::from_vec(image.into_raw(), size).expect("buffer matches its size")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_covers_the_art_but_not_the_corners() {
        let sprites = Sprites::load(pets::BUILTIN_ID).unwrap();
        let mask = sprites.mask(Anim::Idle);
        let hit = |x: f32, y: f32| {
            mask.iter().any(|&(rx, ry, w, h)| x >= rx && x < rx + w && y >= ry && y < ry + h)
        };
        assert!(hit(0.5, 0.7), "body");
        assert!(!hit(0.02, 0.05), "empty corner");
        assert!((0.1..0.6).contains(&sprites.top(Anim::Idle)));
    }

    #[test]
    fn scaled_frames_stay_premultiplied() {
        let mut sprites = Sprites::load(pets::BUILTIN_ID).unwrap();
        for (w, h) in [(115, 125), (192, 208), (384, 416)] {
            let frame = sprites.frame(Anim::Jumping, 2, w, h);
            assert_eq!((frame.width(), frame.height()), (w, h));
            assert!(frame.data().chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
        }
    }
}
