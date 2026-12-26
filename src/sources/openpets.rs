//! openpets.dev has a paged catalog of Codex-format pets, plus a separate
//! catalog of "Motion" pets made of long animated clips. Motion pets are
//! converted to an ordinary sheet when they are installed.

use std::{cmp::Reverse, collections::BTreeMap, io::Cursor};

use anyhow::{Context, Result, ensure};
use image::{
    AnimationDecoder, ImageDecoder, Limits, RgbaImage, codecs::webp::WebPDecoder, imageops,
};
use serde::Deserialize;

use super::{Art, Collection, Page, RemotePet, SourceId, cached, filter, group, members};
use crate::{
    anim::{Anim, CELL_H, CELL_W, Layout, Track},
    http::Client,
};

const CATALOG: &str = "https://openpets.dev/pets/catalog.v3.json";
const MOTION_CATALOG: &str = "https://openpets.dev/pets/motion/catalog.v1.json";
const MAX_CATALOG: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Index {
    pages: Vec<String>,
}

#[derive(Deserialize)]
struct Pets<T> {
    pets: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Classic {
    id: String,
    display_name: String,
    #[serde(default)]
    description: String,
    thumbnail: Option<String>,
    spritesheet: Option<String>,
    /// "western" or "asian".
    category: Option<String>,
    /// Such as "anime" or "halloween".
    subcategory: Option<String>,
    #[serde(default)]
    featured: bool,
    /// Made by OpenPets itself.
    #[serde(default)]
    original: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Motion {
    id: String,
    display_name: String,
    #[serde(default)]
    description: String,
    thumbnail: Option<String>,
    #[serde(default)]
    preview_clips: Vec<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    id: String,
    url: String,
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    Ok(filter(cached(SourceId::Openpets, fetch)?, query, page))
}

/// Collections that go before the subcategories, with their names.
const MAIN_COLLECTIONS: [(&str, &str); 5] = [
    ("is-featured", "Featured"),
    ("is-original", "By OpenPets"),
    ("is-motion", "Motion"),
    ("western", "Western"),
    ("asian", "Asian"),
];

pub fn collections() -> Result<Vec<Collection>> {
    let mut groups = group(&cached(SourceId::Openpets, fetch)?, |id| {
        match MAIN_COLLECTIONS.iter().find(|(main, _)| *main == id) {
            Some((_, name)) => (*name).to_owned(),
            None => title(id),
        }
    });
    groups.sort_by_key(|c| {
        let main = MAIN_COLLECTIONS.iter().position(|(id, _)| *id == c.id);
        (main.unwrap_or(MAIN_COLLECTIONS.len()), Reverse(c.count))
    });
    Ok(groups)
}

pub fn collection(id: &str, query: &str, page: usize) -> Result<Page> {
    Ok(members(cached(SourceId::Openpets, fetch)?, id, query, page))
}

/// Turns "game-characters" into "Game characters".
fn title(id: &str) -> String {
    let mut chars = id.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars.map(|c| if c == '-' { ' ' } else { c })).collect()
}

fn fetch(client: &Client) -> Result<Vec<RemotePet>> {
    let index: Index = serde_json::from_slice(&client.get(CATALOG, MAX_CATALOG)?)?;
    ensure!(index.pages.len() <= 200, "the OpenPets catalog is unexpectedly large");
    let mut pets = Vec::new();
    for url in &index.pages {
        let page: Pets<Classic> = serde_json::from_slice(&client.get(url, MAX_CATALOG)?)?;
        pets.extend(page.pets.into_iter().filter_map(|p| {
            let flags = [(p.featured, "is-featured"), (p.original, "is-original")];
            let flags = flags.into_iter().filter(|(on, _)| *on).map(|(_, id)| id.to_owned());
            Some(RemotePet {
                collections: flags.chain(p.category).chain(p.subcategory).collect(),
                source: SourceId::Openpets,
                art: Art::Sheet(p.spritesheet?),
                id: p.id,
                name: p.display_name,
                description: p.description,
                author: String::new(),
                thumb: p.thumbnail,
                thumb_is_sheet: false,
            })
        }));
    }
    // The Motion catalog is a small extra; the main catalog works without it.
    if let Ok(bytes) = client.get(MOTION_CATALOG, MAX_CATALOG)
        && let Ok(motion) = serde_json::from_slice::<Pets<Motion>>(&bytes)
    {
        pets.extend(motion.pets.into_iter().map(|p| RemotePet {
            source: SourceId::Openpets,
            collections: vec!["is-motion".into()],
            art: Art::Motion(p.preview_clips.into_iter().map(|c| (c.id, c.url)).collect()),
            id: p.id,
            name: p.display_name,
            description: p.description,
            author: String::new(),
            thumb: p.thumbnail,
            thumb_is_sheet: false,
        }));
    }
    Ok(pets)
}

/// Frames kept per clip. Clips run for seconds at 24 fps; keeping them whole
/// would need hundreds of megabytes.
const BAKED_FRAMES: usize = 24;

/// The best clip for each animation, most suitable first.
fn candidates(anim: Anim) -> &'static [&'static str] {
    match anim {
        Anim::Idle => &["idle"],
        Anim::RunningRight | Anim::RunningLeft => &["walk"],
        Anim::Waving => &["greet", "petted"],
        Anim::Jumping => &["celebrate", "spin", "greet"],
        Anim::Failed => &["error", "shrug"],
        Anim::Waiting => &["listening", "greet"],
        Anim::Running => &["processing", "focusing"],
        Anim::Review => &["acknowledge", "petted", "stretch"],
    }
}

/// Downloads the clips we need and lays them out as a sheet.
pub fn bake(client: &Client, clips: &[(String, String)]) -> Result<(RgbaImage, Layout)> {
    let layout_rows = Anim::ALL.len() as u32;
    let mut sheet = RgbaImage::new(BAKED_FRAMES as u32 * CELL_W, layout_rows * CELL_H);
    let mut tracks = BTreeMap::new();
    let mut decoded: BTreeMap<&str, Vec<(RgbaImage, u32)>> = BTreeMap::new();

    for (row, anim) in Anim::ALL.into_iter().enumerate() {
        let Some((id, url)) =
            candidates(anim).iter().find_map(|name| clips.iter().find(|(id, _)| id == name))
        else {
            ensure!(anim != Anim::Idle, "this Motion pet has no idle clip");
            continue;
        };
        if !decoded.contains_key(id.as_str()) {
            let bytes = client.get(url, 16 * 1024 * 1024)?;
            decoded
                .insert(id, sample(&bytes).with_context(|| format!("cannot decode clip {id:?}"))?);
        }
        let frames = &decoded[id.as_str()];
        for (column, (frame, _)) in frames.iter().enumerate() {
            let (x, y) = (i64::from(column as u32 * CELL_W), i64::from(row as u32 * CELL_H));
            // Only the walk to the right is published; mirror it for the left.
            if anim == Anim::RunningLeft {
                imageops::replace(&mut sheet, &imageops::flip_horizontal(frame), x, y);
            } else {
                imageops::replace(&mut sheet, frame, x, y);
            }
        }
        let frames_ms = frames.iter().map(|(_, ms)| *ms).collect();
        tracks.insert(anim, Track { row: row as u32, frames_ms });
    }
    Ok((sheet, Layout { columns: BAKED_FRAMES as u32, rows: layout_rows, tracks, emotions: None }))
}

/// Picks evenly spaced frames and fits each into the bottom of a cell.
fn sample(bytes: &[u8]) -> Result<Vec<(RgbaImage, u32)>> {
    let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    decoder.set_limits(limits)?;
    ensure!(decoder.has_animation(), "not an animated WebP");

    // Shrink while decoding so that only small frames are held in memory.
    let mut frames = Vec::new();
    for frame in decoder.into_frames().take(512) {
        let frame = frame?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let ms = numerator.checked_div(denominator).unwrap_or(40).clamp(10, 1000);
        frames.push((fit(frame.buffer()), ms));
    }
    ensure!(!frames.is_empty(), "the clip has no frames");
    let step = frames.len().div_ceil(BAKED_FRAMES);
    Ok(frames
        .chunks(step)
        .map(|group| (group[0].0.clone(), group.iter().map(|(_, ms)| ms).sum()))
        .collect())
}

fn fit(frame: &RgbaImage) -> RgbaImage {
    let (w, h) = frame.dimensions();
    let scale = (CELL_W as f32 / w as f32).min(CELL_H as f32 / h as f32);
    let (tw, th) = (((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
    let small = imageops::resize(frame, tw, th, imageops::FilterType::Triangle);
    let mut cell = RgbaImage::new(CELL_W, CELL_H);
    imageops::replace(&mut cell, &small, i64::from((CELL_W - tw) / 2), i64::from(CELL_H - th));
    cell
}
