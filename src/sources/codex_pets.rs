//! codex-pets.net has a paged API. Collection searches cache the complete membership.

use std::{collections::HashSet, sync::Mutex};

use anyhow::{Result, ensure};
use serde::{Deserialize, de::DeserializeOwned};

use super::{Art, Collection, PAGE_SIZE, Page, RemotePet, SourceId, cached_as, filter};
use crate::http::{Client, encode};

static COLLECTION_SCAN: Mutex<()> = Mutex::new(());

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
    get_with(&SourceId::CodexPets.client(), path)
}

fn get_with<T: DeserializeOwned>(client: &Client, path: &str) -> Result<T> {
    let url = format!("https://codex-pets.net/api/{path}");
    Ok(serde_json::from_slice(&client.get(&url, 4 * 1024 * 1024)?)?)
}

fn pets(client: &Client, path: &str, page: usize) -> Result<Page> {
    let response: Response =
        get_with(client, &format!("{path}page={}&pageSize={PAGE_SIZE}", page + 1))?;
    Ok(Page { total: response.total, pets: response.pets.into_iter().map(convert).collect() })
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    pets(&SourceId::CodexPets.client(), &format!("pets?q={}&", encode(query.trim())), page)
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

pub fn collection(id: &str, query: &str, page: usize) -> Result<Page> {
    let id = encode(id);
    let path = format!("collections/{id}?");
    if query.trim().is_empty() {
        return pets(&SourceId::CodexPets.client(), &path, page);
    }
    // The collection endpoint ignores search terms. Cache its members so searches within
    // the same collection can filter and page locally.
    let members = {
        let _scan = COLLECTION_SCAN.lock().expect("collection scanning does not panic");
        cached_as(SourceId::CodexPets, &format!("codex-pets-collections/{id}"), |client| {
            read_collection(|page| pets(client, &path, page))
        })?
    };
    Ok(filter(members, query, page))
}

fn read_collection(mut fetch: impl FnMut(usize) -> Result<Page>) -> Result<Vec<RemotePet>> {
    let Page { mut pets, total } = fetch(0)?;
    for page in 1..total.div_ceil(PAGE_SIZE) {
        let next = fetch(page)?;
        ensure!(
            next.total == total && !next.pets.is_empty(),
            "the collection changed while loading"
        );
        pets.extend(next.pets);
    }
    let unique: HashSet<_> = pets.iter().map(|pet| &pet.id).collect();
    ensure!(pets.len() == total && unique.len() == total, "the collection changed while loading");
    Ok(pets)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_past_the_first_api_page_to_search_a_collection() {
        let catalog: Vec<_> = (0..=PAGE_SIZE)
            .map(|i| {
                convert(Entry {
                    id: format!("pet-{i}"),
                    display_name: if i == PAGE_SIZE { "Last pet".into() } else { "Pet".into() },
                    description: String::new(),
                    owner_name: None,
                    spritesheet_url: String::new(),
                    poster_url: None,
                })
            })
            .collect();
        let all = read_collection(|page| Ok(Page::of(catalog.clone(), page))).unwrap();
        let hits = filter(all, "last", 0);
        assert_eq!(hits.total, 1);
        assert_eq!(hits.pets[0].id, format!("pet-{PAGE_SIZE}"));
    }
}
