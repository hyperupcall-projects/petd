//! Turning untrusted artwork into an installed pet.
//!
//! Nothing that was downloaded is ever written to disk as-is. The image is
//! decoded to pixels and encoded again, and the manifest is generated from
//! scratch, so an installed pet can only ever consist of an image we produced
//! and a JSON file we produced. Archives are never downloaded or unpacked.

use std::{
    fs,
    io::Cursor,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, RgbaImage, codecs::webp::WebPEncoder};
use serde::Deserialize;

use crate::{
    anim::{Anim, CELL_H, CELL_W, COLUMNS, Layout, Mood, ROWS_V1, ROWS_V2},
    paths,
    pets::{self, MANIFEST_FILE, Manifest, SHEET_FILE, THUMB_FILE},
};

pub const MAX_SHEET_BYTES: u64 = 24 * 1024 * 1024;

/// Untrusted text describing a pet.
pub struct Details<'a> {
    /// Prefix that keeps ids from different galleries apart.
    pub namespace: &'a str,
    pub id: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub author: &'a str,
    pub source: &'a str,
}

/// Validates a Codex sheet (8x9 or 8x11 cells) and installs it.
pub fn codex_sheet(details: &Details, bytes: &[u8]) -> Result<Manifest> {
    import_codex_sheet(details, bytes, None)
}

fn import_codex_sheet(
    details: &Details,
    bytes: &[u8],
    moods: Option<std::collections::BTreeMap<Mood, Anim>>,
) -> Result<Manifest> {
    ensure!(bytes.len() as u64 <= MAX_SHEET_BYTES, "the sprite sheet is too large");
    // Check the size from the header before spending memory on the pixels.
    let (width, height) = pets::dimensions(bytes).context("not a readable image")?;
    let rows = match (width, height) {
        (w, h) if w == COLUMNS * CELL_W && h == ROWS_V1 * CELL_H => ROWS_V1,
        (w, h) if w == COLUMNS * CELL_W && h == ROWS_V2 * CELL_H => ROWS_V2,
        _ => bail!("not a Codex pet sheet: {width}x{height} pixels"),
    };
    let sheet = pets::decode(bytes, 64 * 1024 * 1024)?;
    let mut layout = Layout::codex(rows);
    layout.moods = moods;
    image(details, &sheet, layout)
}

/// Installs decoded pixels, replacing an earlier install of the same pet.
pub fn image(details: &Details, sheet: &RgbaImage, layout: Layout) -> Result<Manifest> {
    image_into(&paths::pets_dir(), details, sheet, layout)
}

fn image_into(
    root: &Path,
    details: &Details,
    sheet: &RgbaImage,
    layout: Layout,
) -> Result<Manifest> {
    let id = format!("{}--{}", details.namespace, details.id);
    ensure!(pets::is_valid_id(&id), "refusing unusual pet id {:?}", details.id);
    ensure!(layout.is_valid() && sheet.dimensions() == layout.size(), "sheet and layout disagree");
    ensure!(
        !pets::frames(sheet, &layout, crate::anim::Anim::Idle).is_empty(),
        "the sheet has no idle animation"
    );

    let manifest = Manifest {
        name: clean(details.name, 80).unwrap_or_else(|| details.id.to_owned()),
        description: clean(details.description, 400).unwrap_or_default(),
        author: clean(details.author, 80).unwrap_or_default(),
        source: details.source.to_owned(),
        layout,
        id,
    };

    let mut webp = Vec::new();
    WebPEncoder::new_lossless(&mut webp).encode(
        sheet.as_raw(),
        sheet.width(),
        sheet.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    let mut thumb = Cursor::new(Vec::new());
    pets::make_thumbnail(sheet, &manifest.layout).write_to(&mut thumb, ImageFormat::Png)?;

    // Build the folder next to its final place, then swap it in.
    fs::create_dir_all(root).with_context(|| format!("cannot create {}", root.display()))?;
    let staging = root.join(format!(".staging-{}-{}", std::process::id(), manifest.id));
    let _ = fs::remove_dir_all(&staging);
    let result = (|| -> Result<()> {
        fs::create_dir(&staging)?;
        write_plain(&staging.join(MANIFEST_FILE), &serde_json::to_vec_pretty(&manifest)?)?;
        write_plain(&staging.join(SHEET_FILE), &webp)?;
        write_plain(&staging.join(THUMB_FILE), thumb.get_ref())?;
        let target = root.join(&manifest.id);
        if target.exists() {
            fs::remove_dir_all(&target)?;
        }
        fs::rename(&staging, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result.context("cannot save the pet")?;
    Ok(manifest)
}

/// Creates a new file that is never executable, whatever the umask says.
fn write_plain(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.write_all(bytes)?;
    Ok(())
}

/// Strips control and bidirectional formatting characters from gallery text.
pub fn clean(text: &str, max_chars: usize) -> Option<String> {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .take(max_chars)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The part of a third-party `pet.json` that we read.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignManifest {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    pub spritesheet_path: Option<String>,
    #[serde(alias = "petdEmotions")]
    pub petd_moods: Option<std::collections::BTreeMap<Mood, Anim>>,
}

/// Imports a pet folder in the Codex format, such as one made by hatch-pet.
pub fn local_folder(folder: &Path) -> Result<Manifest> {
    let folder =
        folder.canonicalize().with_context(|| format!("cannot open {}", folder.display()))?;
    let manifest = read_local(&folder.join("pet.json"), 64 * 1024)?;
    let foreign: ForeignManifest = serde_json::from_slice(&manifest).context("invalid pet.json")?;

    let sheet_name = foreign.spritesheet_path.as_deref().unwrap_or("spritesheet.webp");
    let sheet = folder.join(sheet_name).canonicalize().context("the sprite sheet is missing")?;
    ensure!(sheet.starts_with(&folder), "the sprite sheet is outside the pet folder");

    let folder_name = folder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let id = slug(if foreign.id.is_empty() { folder_name } else { &foreign.id });
    import_codex_sheet(
        &Details {
            namespace: "local",
            id: &id,
            name: &foreign.display_name,
            description: &foreign.description,
            author: "",
            source: "Local folder",
        },
        &read_local(&sheet, MAX_SHEET_BYTES)?,
        foreign.petd_moods,
    )
}

fn read_local(path: &Path, max: u64) -> Result<Vec<u8>> {
    let meta = fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    ensure!(meta.is_file(), "{} is not a regular file", path.display());
    ensure!(meta.len() <= max, "{} is too large", path.display());
    Ok(fs::read(path)?)
}

/// Local folders may be named anything; map them to a safe id.
pub fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .take(100)
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() { "pet".into() } else { slug.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn details<'a>(id: &'a str, name: &'a str) -> Details<'a> {
        Details { namespace: "test", id, name, description: "", author: "", source: "Test" }
    }

    fn sheet() -> RgbaImage {
        RgbaImage::from_pixel(1536, 1872, Rgba([200, 100, 50, 255]))
    }

    fn png(image: &RgbaImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn installs_only_our_own_non_executable_files() {
        let root = tempfile::tempdir().unwrap();
        let pet = image_into(root.path(), &details("cat", "Cat"), &sheet(), Layout::codex(ROWS_V1))
            .unwrap();

        let mut names = Vec::new();
        for entry in fs::read_dir(root.path().join(&pet.id)).unwrap().flatten() {
            assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o644);
            names.push(entry.file_name().into_string().unwrap());
        }
        names.sort();
        assert_eq!(names, [MANIFEST_FILE, SHEET_FILE, THUMB_FILE]);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1, "staging folder is gone");
    }

    #[test]
    fn payloads_hidden_in_an_image_do_not_survive() {
        // A valid PNG with a script glued to the end is still a valid PNG.
        let mut bytes = png(&sheet());
        bytes.extend_from_slice(b"#!/bin/sh\necho EVILPAYLOAD\n");
        let decoded = pets::decode(&bytes, 64 * 1024 * 1024).unwrap();

        let root = tempfile::tempdir().unwrap();
        let pet =
            image_into(root.path(), &details("x", "X"), &decoded, Layout::codex(ROWS_V1)).unwrap();
        for entry in fs::read_dir(root.path().join(&pet.id)).unwrap().flatten() {
            let content = fs::read(entry.path()).unwrap();
            assert!(!content.windows(11).any(|w| w == b"EVILPAYLOAD"));
        }
    }

    #[test]
    fn rejects_things_that_are_not_sheets() {
        let d = details("x", "X");
        assert!(codex_sheet(&d, b"#!/bin/sh\nrm -rf /\n").is_err());
        assert!(codex_sheet(&d, b"\x7fELF\x02\x01\x01").is_err());
        assert!(
            codex_sheet(&d, b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>").is_err()
        );
        assert!(codex_sheet(&d, &png(&RgbaImage::new(64, 64))).is_err(), "wrong size");
    }

    #[test]
    fn rejects_traversal_ids_and_empty_sheets() {
        let root = tempfile::tempdir().unwrap();
        let layout = Layout::codex(ROWS_V1);
        assert!(
            image_into(root.path(), &details("../../x", "X"), &sheet(), layout.clone()).is_err()
        );
        let blank = RgbaImage::new(1536, 1872);
        assert!(image_into(root.path(), &details("x", "X"), &blank, layout).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn local_folder_cannot_point_outside_itself() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("secret.png"), png(&sheet())).unwrap();
        let pet = root.path().join("pet");
        fs::create_dir(&pet).unwrap();
        fs::write(pet.join("pet.json"), r#"{"id":"a","spritesheetPath":"../secret.png"}"#).unwrap();
        let error = local_folder(&pet).unwrap_err().to_string();
        assert!(error.contains("outside"), "{error}");
    }

    #[test]
    fn gallery_text_is_cleaned() {
        assert_eq!(clean(" Bo\u{202E}ba\n\x1b[31m ", 80).unwrap(), "Boba [31m");
        assert_eq!(clean("\u{202E}\n", 80), None);
        assert_eq!(slug("My Pet!/../x"), "my-pet-----x");
    }
}
