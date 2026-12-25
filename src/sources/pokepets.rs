//! dnnyngyen/codex-pokepets on GitHub. Sprites are fan-use only.

use anyhow::Result;
use serde::Deserialize;

use super::{Art, Collection, Page, RemotePet, SourceId, cached, filter, group, members};

const BASE: &str = "https://raw.githubusercontent.com/dnnyngyen/codex-pokepets/main";

#[derive(Deserialize)]
struct Catalog {
    pets: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    slug: String,
    name: String,
    #[serde(default)]
    description: String,
    r#gen: u32,
    /// "2d" or "3d".
    style: String,
    /// Set for alternate forms, such as "attack" for deoxys-attack.
    #[serde(default)]
    form: Option<String>,
}

fn catalog() -> Result<Vec<RemotePet>> {
    cached(SourceId::Pokepets, |client| {
        let bytes = client.get(&format!("{BASE}/pets.json"), 8 * 1024 * 1024)?;
        let catalog: Catalog = serde_json::from_slice(&bytes)?;
        Ok(catalog.pets.into_iter().map(convert).collect())
    })
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    Ok(filter(catalog()?, query, page))
}

pub fn collections() -> Result<Vec<Collection>> {
    let mut groups = group(&catalog()?, |id| match id {
        "2d" => "Pixel art".into(),
        "3d" => "3D".into(),
        "forms" => "Alternate forms".into(),
        _ => id.replace("gen-", "Generation "),
    });
    // The generations come last, in order.
    groups.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(groups)
}

pub fn collection(id: &str, query: &str, page: usize) -> Result<Page> {
    Ok(members(catalog()?, id, query, page))
}

fn convert(entry: Entry) -> RemotePet {
    // The sheets are only a few dozen kilobytes, so they double as previews.
    let sheet = format!("{BASE}/pets/{}/spritesheet.webp", crate::http::encode(&entry.slug));
    let mut collections = vec![format!("gen-{}", entry.r#gen), entry.style];
    if entry.form.is_some() {
        collections.push("forms".into());
    }
    RemotePet {
        source: SourceId::Pokepets,
        id: entry.slug,
        name: entry.name,
        description: entry.description,
        author: "Nintendo / Game Freak".into(),
        thumb: Some(sheet.clone()),
        thumb_is_sheet: true,
        art: Art::Sheet(sheet),
        collections,
    }
}
