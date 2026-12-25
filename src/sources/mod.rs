//! Pet galleries.

mod codex_pets;
mod local;
mod openpets;
mod petdex;
mod pokepets;

use std::{
    collections::HashSet,
    fs,
    time::{Duration, SystemTime},
};

use anyhow::Result;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    http::{Client, encode},
    install, paths,
    pets::Manifest,
};

/// How long a downloaded catalog is reused.
const CATALOG_TTL: Duration = Duration::from_secs(6 * 60 * 60);
pub const PAGE_SIZE: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceId {
    Petdex,
    CodexPets,
    Openpets,
    Pokepets,
    Local,
}

impl SourceId {
    pub const ALL: [Self; 5] =
        [Self::Petdex, Self::CodexPets, Self::Openpets, Self::Pokepets, Self::Local];

    /// The online ones, which have collections and are shown in the settings
    /// window. The rest are for the command line.
    pub const GALLERIES: [Self; 4] =
        [Self::Petdex, Self::CodexPets, Self::Openpets, Self::Pokepets];

    pub fn key(self) -> &'static str {
        match self {
            Self::Petdex => "petdex",
            Self::CodexPets => "codex-pets",
            Self::Openpets => "openpets",
            Self::Pokepets => "pokepets",
            Self::Local => "local",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Petdex => "Petdex",
            Self::CodexPets => "Codex-Pets.net",
            Self::Openpets => "OpenPets",
            Self::Pokepets => "Codex PokéPets",
            Self::Local => "Your Codex pets",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Petdex => "Community gallery at petdex.dev. Mostly fan art.",
            Self::CodexPets => "Community uploads at codex-pets.net.",
            Self::Openpets => "The OpenPets catalog at openpets.dev.",
            Self::Pokepets => "Pokémon sprites © Nintendo. Personal, non-commercial use only.",
            Self::Local => "Pets in ~/.codex/pets, such as ones you made with hatch-pet.",
        }
    }

    fn hosts(self) -> &'static [&'static str] {
        match self {
            Self::Petdex => &["petdex.dev", "assets.petdex.dev"],
            Self::CodexPets => &["codex-pets.net"],
            Self::Openpets => &["openpets.dev"],
            Self::Pokepets => &["raw.githubusercontent.com"],
            Self::Local => &[],
        }
    }

    fn client(self) -> Client {
        Client::new(self.hosts())
    }

    /// Searches the gallery. `page` starts at zero. Blocks on the network.
    pub fn search(self, query: &str, page: usize) -> Result<Page> {
        match self {
            Self::Petdex => petdex::search(query, page),
            Self::CodexPets => codex_pets::search(query, page),
            Self::Openpets => openpets::search(query, page),
            Self::Pokepets => pokepets::search(query, page),
            Self::Local => local::search(query, page),
        }
    }

    /// Lists the gallery's collections. Blocks on the network.
    pub fn collections(self) -> Result<Vec<Collection>> {
        match self {
            Self::Petdex => petdex::collections(),
            Self::CodexPets => codex_pets::collections(),
            Self::Openpets => openpets::collections(),
            Self::Pokepets => pokepets::collections(),
            Self::Local => Ok(Vec::new()),
        }
    }

    /// The pets in a collection. `page` starts at zero. Blocks on the network.
    pub fn collection(self, id: &str, page: usize) -> Result<Page> {
        self.search_collection(id, "", page)
    }

    /// A page of matching pets from the whole collection. An empty query browses it.
    /// `page` starts at zero. Blocks on the network.
    pub fn search_collection(self, id: &str, query: &str, page: usize) -> Result<Page> {
        match self {
            Self::Petdex => petdex::collection(id, query, page),
            Self::CodexPets => codex_pets::collection(id, query, page),
            Self::Openpets => openpets::collection(id, query, page),
            Self::Pokepets => pokepets::collection(id, query, page),
            Self::Local => anyhow::bail!("{} has no collections", self.name()),
        }
    }
}

/// A group of pets that a gallery put together.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    /// How many pets it has, if the gallery says.
    pub count: Option<usize>,
    /// The pet to picture it with.
    pub cover: Option<RemotePet>,
}

/// A pet offered by a gallery.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemotePet {
    pub source: SourceId,
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    /// A small still image, or a whole sheet when `thumb_is_sheet` is set.
    pub thumb: Option<String>,
    pub thumb_is_sheet: bool,
    pub art: Art,
    /// Ids of the collections it is in, for galleries whose catalog says so.
    pub collections: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Art {
    /// URL of a Codex sprite sheet.
    Sheet(String),
    /// OpenPets Motion: (clip id, URL of an animated WebP).
    Motion(Vec<(String, String)>),
    /// A folder on this computer.
    Folder(std::path::PathBuf),
}

pub struct Page {
    pub pets: Vec<RemotePet>,
    pub total: usize,
}

impl Page {
    fn of(pets: Vec<RemotePet>, page: usize) -> Self {
        let total = pets.len();
        Self { pets: pets.into_iter().skip(page * PAGE_SIZE).take(PAGE_SIZE).collect(), total }
    }
}

impl RemotePet {
    /// The id this pet has once installed.
    pub fn installed_id(&self) -> String {
        format!("{}--{}", self.source.key(), self.id)
    }

    /// Where to see the pet in a web browser.
    pub fn web_page(&self) -> Option<String> {
        let id = encode(&self.id);
        match self.source {
            SourceId::Petdex => Some(format!("https://petdex.dev/pets/{id}")),
            SourceId::CodexPets => Some(format!("https://codex-pets.net/#/pets/{id}")),
            // Its pets have no pages of their own.
            SourceId::Openpets => Some("https://openpets.dev/gallery".into()),
            SourceId::Pokepets => {
                Some(format!("https://github.com/dnnyngyen/codex-pokepets/tree/main/pets/{id}"))
            }
            SourceId::Local => None,
        }
    }

    fn details(&self) -> install::Details<'_> {
        install::Details {
            namespace: self.source.key(),
            id: &self.id,
            name: &self.name,
            description: &self.description,
            author: &self.author,
            source: self.source.name(),
        }
    }

    /// Downloads, sanitises and installs the pet. Blocks on the network.
    pub fn install(&self) -> Result<Manifest> {
        match &self.art {
            Art::Sheet(url) => {
                let bytes = self.source.client().get(url, install::MAX_SHEET_BYTES)?;
                install::codex_sheet(&self.details(), &bytes)
            }
            Art::Motion(clips) => {
                let (sheet, layout) = openpets::bake(&self.source.client(), clips)?;
                install::image(&self.details(), &sheet, layout)
            }
            Art::Folder(path) => install::local_folder(path),
        }
    }

    /// Fetches the encoded preview image. Blocks on the network.
    pub fn fetch_thumb(&self) -> Result<Vec<u8>> {
        match (&self.thumb, &self.art) {
            (Some(url), _) => self.source.client().get(url, install::MAX_SHEET_BYTES),
            (None, Art::Folder(path)) => local::sheet_bytes(path),
            (None, _) => anyhow::bail!("no preview available"),
        }
    }
}

/// Finds a pet by exact id.
pub fn find(source: SourceId, id: &str) -> Result<RemotePet> {
    for page in 0.. {
        let found = source.search(id, page)?;
        let last = found.pets.len() < PAGE_SIZE;
        if let Some(pet) = found.pets.into_iter().find(|p| p.id == id) {
            return Ok(pet);
        }
        // Exact ids rank first in every source, so a few pages are plenty.
        if last || page >= 4 {
            break;
        }
    }
    anyhow::bail!("{} has no pet called {id:?}", source.name())
}

/// Case-insensitive search over a complete catalog; exact id matches first.
fn filter(pets: Vec<RemotePet>, query: &str, page: usize) -> Page {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Page::of(pets, page);
    }
    let mut hits: Vec<_> = pets
        .into_iter()
        .filter(|p| {
            p.id.to_lowercase().contains(&query)
                || p.name.to_lowercase().contains(&query)
                || p.description.to_lowercase().contains(&query)
        })
        .collect();
    hits.sort_by_key(|p| {
        let (id, name) = (p.id.to_lowercase(), p.name.to_lowercase());
        // Stable sort: the catalog's own order is kept within each rank.
        match () {
            () if id == query || name == query => 0,
            () if name.contains(&query) || id.contains(&query) => 1,
            () => 2,
        }
    });
    Page::of(hits, page)
}

/// The pets of a complete catalog that are in the collection `id`.
fn members(mut pets: Vec<RemotePet>, id: &str, query: &str, page: usize) -> Page {
    pets.retain(|p| p.collections.iter().any(|c| c == id));
    filter(pets, query, page)
}

/// Every collection that the pets of a complete catalog are in.
fn group(pets: &[RemotePet], name: impl Fn(&str) -> String) -> Vec<Collection> {
    let mut groups: Vec<(&str, Vec<&RemotePet>)> = Vec::new();
    for pet in pets {
        for id in &pet.collections {
            match groups.iter_mut().find(|(other, _)| other == id) {
                Some((_, members)) => members.push(pet),
                None => groups.push((id, vec![pet])),
            }
        }
    }
    let mut covers = HashSet::new();
    groups
        .into_iter()
        .map(|(id, members)| {
            // Collections overlap; picture each with a different pet if possible.
            let cover = members.iter().find(|p| !covers.contains(&p.id)).unwrap_or(&members[0]);
            covers.insert(&cover.id);
            Collection {
                id: id.to_owned(),
                name: name(id),
                count: Some(members.len()),
                cover: Some((*cover).clone()),
            }
        })
        .collect()
}

/// Returns a gallery's cached catalog, refreshing it when stale.
fn cached<T: Serialize + DeserializeOwned>(
    source: SourceId,
    fetch: impl FnOnce(&Client) -> Result<T>,
) -> Result<T> {
    cached_as(source, source.key(), fetch)
}

/// Like `cached`, for something other than the catalog. `name` must be safe to
/// use as a path. If the refresh fails, a stale copy is better than nothing.
fn cached_as<T: Serialize + DeserializeOwned>(
    source: SourceId,
    name: &str,
    fetch: impl FnOnce(&Client) -> Result<T>,
) -> Result<T> {
    let path = paths::cache_dir().join(format!("{name}.json"));
    let stored = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<T>(&b).ok());
    let fresh = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < CATALOG_TTL);
    match (stored, fresh) {
        (Some(catalog), true) => Ok(catalog),
        (stored, _) => match fetch(&source.client()) {
            Ok(catalog) => {
                // The cache is an optimisation; failing to write it is fine.
                let _ = paths::write_atomic(&path, &serde_json::to_vec(&catalog)?);
                Ok(catalog)
            }
            Err(e) => stored.ok_or(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pet(id: &str, name: &str, description: &str) -> RemotePet {
        RemotePet {
            source: SourceId::Petdex,
            id: id.into(),
            name: name.into(),
            description: description.into(),
            author: String::new(),
            thumb: None,
            thumb_is_sheet: false,
            art: Art::Sheet(String::new()),
            collections: Vec::new(),
        }
    }

    #[test]
    fn groups_a_catalog_into_collections() {
        let tagged = |id: &str, collections: &[&str]| RemotePet {
            collections: collections.iter().map(|c| (*c).to_owned()).collect(),
            ..pet(id, id, "")
        };
        let pets = vec![tagged("a", &["new", "cats"]), tagged("b", &["cats"]), tagged("c", &[])];
        let groups = group(&pets, str::to_uppercase);
        let summary: Vec<_> = groups
            .iter()
            .map(|c| (&*c.name, c.count.unwrap(), &*c.cover.as_ref().unwrap().id))
            .collect();
        assert_eq!(summary, [("NEW", 1, "a"), ("CATS", 2, "b")]);

        let page = members(pets, "cats", "", 0);
        assert_eq!(page.total, 2);
        assert_eq!(page.pets.iter().map(|p| &*p.id).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn collection_search_filters_members_before_paging() {
        let mut pets: Vec<_> = (0..PAGE_SIZE)
            .map(|i| RemotePet {
                collections: vec!["cats".into()],
                ..pet(&format!("cat-{i}"), "Cat", "")
            })
            .collect();
        pets.push(pet("outside", "Tabby", ""));
        pets.push(RemotePet { collections: vec!["cats".into()], ..pet("inside", "Tabby", "") });

        let page = members(pets, "cats", " TABBY ", 0);
        assert_eq!(page.total, 1);
        assert_eq!(page.pets[0].id, "inside");
    }

    #[test]
    fn web_pages_stay_on_the_gallery() {
        let odd = pet("../a?b#c", "", "");
        assert_eq!(odd.web_page().unwrap(), "https://petdex.dev/pets/..%2Fa%3Fb%23c");
    }

    #[test]
    fn exact_matches_rank_first() {
        let pets =
            vec![pet("a", "A", "likes boba"), pet("boba-2", "Boba 2", ""), pet("boba", "Boba", "")];
        let page = filter(pets, "BOBA", 0);
        assert_eq!(page.total, 3);
        assert_eq!(page.pets.iter().map(|p| &*p.id).collect::<Vec<_>>(), ["boba", "boba-2", "a"]);
    }

    #[test]
    fn pages_do_not_overlap() {
        let pets: Vec<_> = (0..30).map(|i| pet(&format!("p{i}"), "x", "")).collect();
        let first = filter(pets.clone(), "", 0);
        let second = filter(pets, "", 1);
        assert_eq!((first.pets.len(), second.pets.len()), (PAGE_SIZE, 30 - PAGE_SIZE));
        assert_eq!(second.pets[0].id, format!("p{PAGE_SIZE}"));
    }
}
