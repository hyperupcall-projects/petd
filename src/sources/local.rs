//! Pets already on this computer in Codex's own folder.

use std::{env, fs, path::Path, path::PathBuf};

use anyhow::{Context, Result, ensure};

use super::{Art, Page, RemotePet, SourceId, filter};
use crate::{
    install::{self, ForeignManifest},
    paths,
};

fn codex_pets_dir() -> PathBuf {
    env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths::home().join(".codex"))
        .join("pets")
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    let mut pets: Vec<_> = fs::read_dir(codex_pets_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| read(&entry.path()))
        .collect();
    pets.sort_by_key(|p| p.name.to_lowercase());
    Ok(filter(pets, query, page))
}

fn read(folder: &Path) -> Option<RemotePet> {
    let bytes = fs::read(folder.join("pet.json")).ok()?;
    let manifest: ForeignManifest = serde_json::from_slice(&bytes).ok()?;
    let folder_name = folder.file_name()?.to_str()?;
    let id = install::slug(if manifest.id.is_empty() { folder_name } else { &manifest.id });
    Some(RemotePet {
        source: SourceId::Local,
        name: if manifest.display_name.is_empty() { id.clone() } else { manifest.display_name },
        id,
        description: manifest.description,
        author: String::new(),
        thumb: None,
        thumb_is_sheet: true,
        art: Art::Folder(folder.to_path_buf()),
        collections: Vec::new(),
    })
}

pub fn sheet_bytes(folder: &Path) -> Result<Vec<u8>> {
    let manifest: ForeignManifest = serde_json::from_slice(&fs::read(folder.join("pet.json"))?)?;
    let name = manifest.spritesheet_path.as_deref().unwrap_or("spritesheet.webp");
    let sheet = folder.join(name).canonicalize().context("the sprite sheet is missing")?;
    ensure!(
        sheet.starts_with(folder.canonicalize()?),
        "the sprite sheet is outside the pet folder"
    );
    ensure!(
        fs::metadata(&sheet)?.len() <= install::MAX_SHEET_BYTES,
        "the sprite sheet is too large"
    );
    Ok(fs::read(sheet)?)
}
