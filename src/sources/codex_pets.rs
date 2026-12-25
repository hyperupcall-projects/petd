//! codex-pets.net has a paged search API, so nothing is cached.

use anyhow::Result;
use serde::Deserialize;

use super::{Art, PAGE_SIZE, Page, RemotePet, SourceId};
use crate::http::encode;

#[derive(Deserialize)]
struct Response {
    pets: Vec<Entry>,
    total: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    owner_name: Option<String>,
    spritesheet_url: String,
    #[serde(default)]
    poster_url: Option<String>,
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    let url = format!(
        "https://codex-pets.net/api/pets?q={}&page={}&pageSize={PAGE_SIZE}",
        encode(query.trim()),
        page + 1
    );
    let bytes = SourceId::CodexPets.client().get(&url, 4 * 1024 * 1024)?;
    let response: Response = serde_json::from_slice(&bytes)?;
    Ok(Page { total: response.total, pets: response.pets.into_iter().map(convert).collect() })
}

fn convert(entry: Entry) -> RemotePet {
    RemotePet {
        source: SourceId::CodexPets,
        id: entry.id,
        name: entry.display_name,
        description: entry.description,
        author: entry.owner_name.unwrap_or_default(),
        thumb: entry.poster_url,
        thumb_is_sheet: false,
        art: Art::Sheet(entry.spritesheet_url),
    }
}
