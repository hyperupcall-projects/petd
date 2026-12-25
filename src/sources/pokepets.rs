//! dnnyngyen/codex-pokepets on GitHub. Sprites are fan-use only.

use anyhow::Result;
use serde::Deserialize;

use super::{Art, Page, RemotePet, SourceId, cached, filter};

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
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    let pets = cached(SourceId::Pokepets, |client| {
        let bytes = client.get(&format!("{BASE}/pets.json"), 8 * 1024 * 1024)?;
        let catalog: Catalog = serde_json::from_slice(&bytes)?;
        Ok(catalog.pets.into_iter().map(convert).collect())
    })?;
    Ok(filter(pets, query, page))
}

fn convert(entry: Entry) -> RemotePet {
    // The sheets are only a few dozen kilobytes, so they double as previews.
    let sheet = format!("{BASE}/pets/{}/spritesheet.webp", crate::http::encode(&entry.slug));
    RemotePet {
        source: SourceId::Pokepets,
        id: entry.slug,
        name: entry.name,
        description: entry.description,
        author: "Nintendo / Game Freak".into(),
        thumb: Some(sheet.clone()),
        thumb_is_sheet: true,
        art: Art::Sheet(sheet),
    }
}
