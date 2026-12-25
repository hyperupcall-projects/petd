//! codex-pets.net has a paged API, so nothing is cached.

use anyhow::Result;
use serde::{Deserialize, de::DeserializeOwned};

use super::{Art, Collection, PAGE_SIZE, Page, RemotePet, SourceId};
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

#[derive(Deserialize)]
struct Collections {
    collections: Vec<Group>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    slug: String,
    display_name: String,
    pet_count: usize,
    #[serde(default)]
    top_pets: Vec<Entry>,
}

fn get<T: DeserializeOwned>(path: &str) -> Result<T> {
    let url = format!("https://codex-pets.net/api/{path}");
    Ok(serde_json::from_slice(&SourceId::CodexPets.client().get(&url, 4 * 1024 * 1024)?)?)
}

fn pets(path: &str, page: usize) -> Result<Page> {
    let response: Response = get(&format!("{path}page={}&pageSize={PAGE_SIZE}", page + 1))?;
    Ok(Page { total: response.total, pets: response.pets.into_iter().map(convert).collect() })
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    pets(&format!("pets?q={}&", encode(query.trim())), page)
}

pub fn collections() -> Result<Vec<Collection>> {
    let response: Collections = get("collections")?;
    let groups = response.collections.into_iter().filter(|g| g.pet_count > 0);
    Ok(groups
        .map(|g| Collection {
            id: g.slug,
            name: g.display_name,
            count: Some(g.pet_count),
            cover: g.top_pets.into_iter().next().map(convert),
        })
        .collect())
}

pub fn collection(id: &str, page: usize) -> Result<Page> {
    pets(&format!("collections/{}?", encode(id)), page)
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
        collections: Vec::new(),
    }
}
