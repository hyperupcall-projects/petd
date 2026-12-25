//! petdex.dev publishes one manifest listing every approved pet.

use anyhow::Result;
use serde::Deserialize;

use super::{Art, Page, RemotePet, SourceId, cached, filter};

#[derive(Deserialize)]
struct Catalog {
    pets: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    slug: String,
    display_name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    submitted_by: Option<String>,
    spritesheet_url: String,
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    let pets = cached(SourceId::Petdex, |client| {
        let bytes = client.get("https://petdex.dev/api/manifest", 32 * 1024 * 1024)?;
        let catalog: Catalog = serde_json::from_slice(&bytes)?;
        Ok(catalog.pets.into_iter().map(convert).collect())
    })?;
    Ok(filter(pets, query, page))
}

fn convert(entry: Entry) -> RemotePet {
    RemotePet {
        source: SourceId::Petdex,
        thumb: Some(format!(
            "https://assets.petdex.dev/pets/{}/thumb.webp",
            crate::http::encode(&entry.slug)
        )),
        thumb_is_sheet: false,
        id: entry.slug,
        name: entry.display_name,
        description: entry.kind,
        author: entry.submitted_by.unwrap_or_default(),
        art: Art::Sheet(entry.spritesheet_url),
    }
}
