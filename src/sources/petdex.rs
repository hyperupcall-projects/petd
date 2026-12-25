//! petdex.dev publishes one manifest listing every approved pet. It has no API
//! for collections, so those are read from the structured data (JSON-LD) that
//! its pages carry for search engines.

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;

use super::{Art, Collection, Page, RemotePet, SourceId, cached, cached_as, filter};
use crate::{http::Client, pets};

const COLLECTIONS: &str = "https://petdex.dev/collections";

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

fn catalog() -> Result<Vec<RemotePet>> {
    cached(SourceId::Petdex, |client| {
        let bytes = client.get("https://petdex.dev/api/manifest", 32 * 1024 * 1024)?;
        let catalog: Catalog = serde_json::from_slice(&bytes)?;
        Ok(catalog.pets.into_iter().map(convert).collect())
    })
}

pub fn search(query: &str, page: usize) -> Result<Page> {
    Ok(filter(catalog()?, query, page))
}

pub fn collections() -> Result<Vec<Collection>> {
    cached_as(SourceId::Petdex, "petdex-collections", |client| {
        read_collections(&page(client, COLLECTIONS)?, &catalog()?)
    })
}

pub fn collection(id: &str, query: &str, page_number: usize) -> Result<Page> {
    // The id is about to become part of a file name.
    ensure!(pets::is_valid_id(id), "invalid collection {id:?}");
    let slugs = cached_as(SourceId::Petdex, &format!("petdex-collections/{id}"), |client| {
        let items = items(&page(client, &format!("{COLLECTIONS}/{id}"))?, "pets")?;
        Ok(items.into_iter().map(|(slug, _)| slug).collect::<Vec<_>>())
    })?;
    let mut pets: HashMap<_, _> = catalog()?.into_iter().map(|p| (p.id.clone(), p)).collect();
    Ok(filter(slugs.iter().filter_map(|slug| pets.remove(slug)).collect(), query, page_number))
}

fn page(client: &Client, url: &str) -> Result<String> {
    Ok(String::from_utf8(client.get(url, 16 * 1024 * 1024)?)?)
}

/// The (slug, name) pairs in a page's main list, which links to `kind`.
fn items(html: &str, kind: &str) -> Result<Vec<(String, String)>> {
    let prefix = format!("https://petdex.dev/{kind}/");
    let documents = html.split("application/ld+json").skip(1).filter_map(|rest| {
        let json = rest.split_once('>')?.1.split("</script>").next()?;
        serde_json::from_str::<Value>(json).ok()
    });
    let list = documents
        .flat_map(|document| match &document["@graph"] {
            Value::Array(nodes) => nodes.clone(),
            _ => vec![document],
        })
        .find_map(|node| node["mainEntity"]["itemListElement"].as_array().cloned())
        .context("Petdex changed its pages, so its collections cannot be read")?;
    Ok(list
        .iter()
        .filter_map(|item| {
            let slug = item["url"].as_str()?.strip_prefix(&prefix)?;
            pets::is_valid_id(slug).then_some(())?;
            Some((slug.to_owned(), item["name"].as_str()?.to_owned()))
        })
        .collect())
}

fn read_collections(html: &str, catalog: &[RemotePet]) -> Result<Vec<Collection>> {
    let by_sheet: HashMap<_, _> = catalog
        .iter()
        .filter_map(|pet| match &pet.art {
            Art::Sheet(url) => Some((url.as_str(), pet)),
            _ => None,
        })
        .collect();
    // Only the visible cards have the sizes and pictures. They are not meant to
    // be read by programs, so do without if they change.
    let mut cards: HashMap<_, _> = html
        .split("<article ")
        .skip(1)
        .filter_map(|card| {
            let slug = card.split_once("href=\"/collections/")?.1.split('"').next()?;
            let count = card.split("</span>").find_map(|text| {
                text.rsplit('>').next()?.strip_suffix(" pets")?.parse::<usize>().ok()
            });
            let pictured: Vec<_> = card
                .split("--sprite-url:url(")
                .skip(1)
                .filter_map(|rest| by_sheet.get(rest.split(')').next()?))
                .collect();
            // The one in the middle is in front.
            let cover = pictured.get(pictured.len() / 2).map(|pet| (**pet).clone());
            Some((slug, (count, cover)))
        })
        .collect();
    Ok(items(html, "collections")?
        .into_iter()
        .map(|(id, name)| {
            let (count, cover) = cards.remove(id.as_str()).unwrap_or_default();
            Collection { id, name, count, cover }
        })
        .collect())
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
        collections: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"
        <script type="application/ld+json">{"@graph":[{"@type":"WebSite"},{"mainEntity":{
            "itemListElement":[
                {"url":"https://petdex.dev/collections/cats","name":"Cats & co"},
                {"url":"https://petdex.dev/collections/../../x","name":"Escape"},
                {"url":"https://evil.example/collections/y","name":"Elsewhere"},
                {"url":"https://petdex.dev/collections/dogs","name":"Dogs"}]}}]}</script>
        <article class="card"><a href="/collections/cats">
            <i style="--sprite-url:url(https://assets.petdex.dev/a.webp);"></i>
            <span>Featured</span><span class="tag">12 pets</span></article>"#;

    #[test]
    fn reads_collections_from_a_page() {
        let pet = convert(Entry {
            slug: "tom".into(),
            display_name: "Tom".into(),
            kind: String::new(),
            submitted_by: None,
            spritesheet_url: "https://assets.petdex.dev/a.webp".into(),
        });
        let found = read_collections(PAGE, &[pet]).unwrap();
        let summary: Vec<_> = found
            .iter()
            .map(|c| (&*c.id, &*c.name, c.count, c.cover.as_ref().map(|p| &*p.id)))
            .collect();
        assert_eq!(
            summary,
            [("cats", "Cats & co", Some(12), Some("tom")), ("dogs", "Dogs", None, None)]
        );
    }

    #[test]
    fn pages_without_a_list_are_an_error() {
        assert!(items("<html></html>", "pets").is_err());
    }
}
