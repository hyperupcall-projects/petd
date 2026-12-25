//! Installed pets: a `pet.json` manifest, a `sheet.webp` and a `thumb.png`.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, ImageReader, Limits, RgbaImage, imageops};
use serde::{Deserialize, Serialize};

use crate::{
    anim::{Anim, CELL_H, CELL_W, Layout, ROWS_V1},
    paths,
};

pub const BUILTIN_ID: &str = "pip";
const BUILTIN_SHEET: &[u8] = include_bytes!("../assets/pip.webp");

pub const MANIFEST_FILE: &str = "pet.json";
pub const SHEET_FILE: &str = "sheet.webp";
pub const THUMB_FILE: &str = "thumb.png";

/// Largest sheet we decode: a baked OpenPets Motion pet.
const MAX_SHEET_ALLOC: u64 = 96 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// Human-readable origin, e.g. "Petdex".
    #[serde(default)]
    pub source: String,
    pub layout: Layout,
}

fn builtin() -> Manifest {
    Manifest {
        id: BUILTIN_ID.into(),
        name: "Pip".into(),
        description: "A round little cat in a blue scarf.".into(),
        author: "petd".into(),
        source: "Built in".into(),
        layout: Layout::codex(ROWS_V1),
    }
}

/// Ids become directory names, so they are restricted to a safe alphabet.
pub fn is_valid_id(id: &str) -> bool {
    id.len() <= 200
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn dir_of(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(is_valid_id(id), "invalid pet id {id:?}");
    Ok(root.join(id))
}

/// All usable pets, built-in first, then by name. Broken folders are skipped.
pub fn list() -> Vec<Manifest> {
    let mut pets: Vec<_> = fs::read_dir(paths::pets_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| manifest(entry.file_name().to_str()?).ok())
        .collect();
    pets.sort_by_key(|p| p.name.to_lowercase());
    pets.insert(0, builtin());
    pets
}

pub fn manifest(id: &str) -> Result<Manifest> {
    if id == BUILTIN_ID {
        return Ok(builtin());
    }
    let path = dir_of(&paths::pets_dir(), id)?.join(MANIFEST_FILE);
    let text = fs::read(&path).with_context(|| format!("pet {id:?} is not installed"))?;
    let manifest: Manifest =
        serde_json::from_slice(&text).with_context(|| format!("invalid {}", path.display()))?;
    ensure!(manifest.id == id && manifest.layout.is_valid(), "invalid {}", path.display());
    Ok(manifest)
}

pub fn load(id: &str) -> Result<(Manifest, RgbaImage)> {
    let manifest = manifest(id)?;
    let sheet = if id == BUILTIN_ID {
        decode(BUILTIN_SHEET, MAX_SHEET_ALLOC)?
    } else {
        decode(&fs::read(dir_of(&paths::pets_dir(), id)?.join(SHEET_FILE))?, MAX_SHEET_ALLOC)?
    };
    ensure!(sheet.dimensions() == manifest.layout.size(), "sheet of {id:?} has the wrong size");
    Ok((manifest, sheet))
}

pub fn thumbnail(id: &str) -> Result<RgbaImage> {
    if id == BUILTIN_ID {
        let (manifest, sheet) = load(id)?;
        return Ok(make_thumbnail(&sheet, &manifest.layout));
    }
    decode(&fs::read(dir_of(&paths::pets_dir(), id)?.join(THUMB_FILE))?, 4 * 1024 * 1024)
}

pub fn remove(id: &str) -> Result<()> {
    if id == BUILTIN_ID {
        bail!("the built-in pet cannot be removed");
    }
    // Reading the manifest first proves this is one of our folders.
    manifest(id)?;
    let dir = dir_of(&paths::pets_dir(), id)?;
    fs::remove_dir_all(&dir).with_context(|| format!("cannot remove {}", dir.display()))
}

/// Decodes a PNG or WebP, whatever it claims to be, within a memory limit.
pub fn decode(bytes: &[u8], max_alloc: u64) -> Result<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::WebP)),
        "not a PNG or WebP image"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let image = reader.decode().context("cannot decode the image")?;
    Ok(image.into_rgba8())
}

/// Reads an image's size without decoding its pixels.
pub fn dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    Ok(ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_dimensions()?)
}

/// The cells of one animation that actually contain artwork, with durations.
/// Community sheets sometimes draw fewer frames than the format allows, and
/// playing the blank cells would make the pet flicker.
pub fn frames(sheet: &RgbaImage, layout: &Layout, anim: Anim) -> Vec<(RgbaImage, u32)> {
    let Some(track) = layout.tracks.get(&anim) else { return Vec::new() };
    let cells = track.frames_ms.iter().enumerate().map(|(column, &ms)| {
        let (x, y) = (column as u32 * CELL_W, track.row * CELL_H);
        (imageops::crop_imm(sheet, x, y, CELL_W, CELL_H).to_image(), ms)
    });
    cells.filter(|(cell, _)| cell.pixels().any(|p| p[3] > 8)).collect()
}

pub fn make_thumbnail(sheet: &RgbaImage, layout: &Layout) -> RgbaImage {
    let frame = frames(sheet, layout, Anim::Idle)
        .into_iter()
        .next()
        .map_or_else(|| RgbaImage::new(CELL_W, CELL_H), |(frame, _)| frame);
    imageops::resize(&frame, CELL_W / 2, CELL_H / 2, imageops::FilterType::Triangle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_escape_the_pets_directory() {
        for bad in ["", "..", "../x", "a/b", "/etc", ".hidden", "a b", "a\0", "é", "-rf"] {
            assert!(!is_valid_id(bad), "{bad:?}");
        }
        assert!(is_valid_id("petdex--boba_2"));
    }

    #[test]
    fn builtin_pet_has_every_animation() {
        let (manifest, sheet) = load(BUILTIN_ID).unwrap();
        for anim in Anim::ALL {
            let expected = manifest.layout.tracks[&anim].frames_ms.len();
            assert_eq!(frames(&sheet, &manifest.layout, anim).len(), expected, "{anim:?}");
        }
    }
}
