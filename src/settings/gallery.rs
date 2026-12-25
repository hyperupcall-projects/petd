//! Browsing, searching and installing pets from the galleries.

use std::{
    collections::{HashMap, HashSet},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use crate::{
    anim::{CELL_H, CELL_W, COLUMNS, Layout, ROWS_V1, ROWS_V2},
    pets,
    sources::{Collection, PAGE_SIZE, Page, RemotePet, SourceId},
};
use eframe::egui::{self, Align, RichText, Sense, Ui, Vec2};
use image::{RgbaImage, imageops};

use super::{Settings, widgets::*};

const THUMB_THREADS: usize = 6;
/// Minimum target width of a sprite tile.
const TILE: f32 = 142.0;
const SPRITE: Vec2 = Vec2::new(94.0, 102.0);
const SHELF_SPRITE: Vec2 = Vec2::new(60.0, 66.0);
const SHELF_TILE: f32 = 108.0;
const SHELF_PETS: usize = 4;
const SHELVES_PER_BATCH: usize = 3;
/// Rows shown for each gallery when searching all of them.
const PREVIEW_ROWS: usize = 2;

enum Event {
    Collections(SourceId, Result<Vec<Collection>, String>),
    Shelf(SourceId, String, Result<Page, String>),
    /// Pets for the visit with this number.
    Found {
        visit: u64,
        source: SourceId,
        all_pets: bool,
        result: Result<Page, String>,
    },
    Thumb(u64, String, Option<RgbaImage>),
    Installed(String, Result<String, String>),
    /// The web browser was asked to open a page.
    Visited(Result<(), String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum View {
    Pets(Browse),
    /// Global results, optionally narrowed to one gallery through its result section.
    Search(Option<SourceId>, String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Browse {
    source: SourceId,
    /// The collection's (id, name), or `None` for All pets in the gallery.
    collection: Option<(String, String)>,
    query: String,
}

/// One gallery's share of the pets on screen.
struct Section {
    source: SourceId,
    /// `None` while loading.
    results: Option<Result<Page, String>>,
}

type ShelfPreviews = HashMap<(SourceId, String), Option<Result<Page, String>>>;

pub struct Gallery {
    ctx: egui::Context,
    sender: Sender<Event>,
    events: Receiver<Event>,

    /// The galleries that are turned on.
    sources: Vec<SourceId>,
    view: View,
    page: usize,
    /// Where to go when leaving the search results.
    before_search: (Browse, usize),
    global_query: String,
    local_query: String,

    /// Kept while the window is open. `None` while loading.
    collections: HashMap<SourceId, Option<Result<Vec<Collection>, String>>>,
    totals: HashMap<SourceId, usize>,
    sections: Vec<Section>,
    show_shelves: bool,
    shelf_limit: usize,
    shelves: ShelfPreviews,
    thumbs: Thumbs,
    installing: HashSet<String>,
    message: Option<Result<String, String>>,
}

/// Something that was clicked.
enum Action {
    Open(View, usize),
    RetryPets,
    RetryCollections(SourceId),
    RetryShelf(SourceId, String),
    ShowMoreShelves,
    SetShelves(bool),
    Install(RemotePet),
    Use(String),
    /// Open this address in the web browser.
    Visit(String),
}

impl Gallery {
    pub fn new(ctx: egui::Context) -> Self {
        let (sender, events) = mpsc::channel();
        let browse =
            Browse { source: SourceId::GALLERIES[0], collection: None, query: String::new() };
        Self {
            thumbs: Thumbs::new(&ctx, &sender),
            ctx,
            sender,
            events,
            // The page fills this in when it is first shown.
            sources: Vec::new(),
            before_search: (browse.clone(), 0),
            view: View::Pets(browse),
            page: 0,
            global_query: String::new(),
            local_query: String::new(),
            collections: HashMap::new(),
            totals: HashMap::new(),
            sections: Vec::new(),
            show_shelves: false,
            shelf_limit: SHELVES_PER_BATCH,
            shelves: HashMap::new(),
            installing: HashSet::new(),
            message: None,
        }
    }

    /// Runs `work` on a thread and wakes the window when it is done.
    fn spawn(&self, work: impl FnOnce() -> Event + Send + 'static) {
        let (sender, ctx) = (self.sender.clone(), self.ctx.clone());
        thread::spawn(move || {
            let _ = sender.send(work());
            ctx.request_repaint();
        });
    }

    fn open(&mut self, view: View, page: usize) {
        let previous_source = self.browse().source;
        match (&self.view, &view) {
            (View::Pets(browse), View::Search(..)) => {
                self.before_search = (browse.clone(), self.page);
            }
            (_, View::Pets(browse)) => {
                self.global_query.clear();
                self.local_query.clone_from(&browse.query);
            }
            _ => {}
        }
        if let View::Search(_, query) = &view {
            self.global_query.clone_from(query);
        }
        self.view = view;
        self.page = page;
        self.message = None;
        let source = self.browse().source;
        if source != previous_source {
            self.shelf_limit = SHELVES_PER_BATCH;
        }
        if !self.collections.contains_key(&source) {
            self.load_collections(source);
        }
        self.load_pets();
    }

    fn browse(&self) -> &Browse {
        match &self.view {
            View::Pets(browse) => browse,
            View::Search(..) => &self.before_search.0,
        }
    }

    fn back_to_browse(&self) -> Action {
        Action::Open(View::Pets(self.before_search.0.clone()), self.before_search.1)
    }

    fn load_collections(&mut self, source: SourceId) {
        self.collections.insert(source, None);
        self.spawn(move || {
            Event::Collections(source, source.collections().map_err(|e| format!("{e:#}")))
        });
    }

    /// Shelves replace the unfiltered All pets grid. Searches and individual collections
    /// continue to show their matching pets in the grid.
    fn shelves_visible(&self) -> bool {
        self.show_shelves
            && matches!(&self.view, View::Pets(browse) if browse.collection.is_none() && browse.query.is_empty())
    }

    fn set_shelves(&mut self, show: bool) {
        self.show_shelves = show;
        if show && !self.shelves_visible() {
            let browse =
                Browse { source: self.browse().source, collection: None, query: String::new() };
            self.open(View::Pets(browse), 0);
        }
        self.ctx.request_repaint();
    }

    fn load_shelves(&mut self) {
        let source = self.browse().source;
        let Some(Some(Ok(collections))) = self.collections.get(&source) else { return };
        let pending: Vec<_> = collections
            .iter()
            .filter(|group| group.count != Some(0))
            .take(self.shelf_limit)
            .filter_map(|group| {
                let key = (source, group.id.clone());
                (!self.shelves.contains_key(&key)).then_some(key.1)
            })
            .collect();
        for id in pending {
            self.load_shelf(source, id);
        }
    }

    fn load_shelf(&mut self, source: SourceId, id: String) {
        self.shelves.insert((source, id.clone()), None);
        self.spawn(move || {
            let result = source
                .collection(&id, 0)
                .map(|mut page| {
                    page.pets.truncate(SHELF_PETS);
                    page
                })
                .map_err(|e| format!("{e:#}"));
            Event::Shelf(source, id, result)
        });
    }

    /// Fetches what the current view needs.
    fn load_pets(&mut self) {
        let visit = self.thumbs.next_visit();
        self.sections.clear();
        let sources = match &self.view {
            View::Pets(browse) => vec![browse.source],
            View::Search(Some(source), _) => vec![*source],
            View::Search(None, _) => self.sources.clone(),
        };
        for source in sources {
            self.sections.push(Section { source, results: None });
            let (view, page) = (self.view.clone(), self.page);
            self.spawn(move || {
                let all_pets = matches!(&view, View::Pets(browse) if browse.collection.is_none() && browse.query.is_empty());
                let result = match &view {
                    View::Pets(browse) => match &browse.collection {
                        Some((id, _)) => source.search_collection(id, &browse.query, page),
                        None => source.search(&browse.query, page),
                    },
                    View::Search(_, query) => source.search(query, page),
                };
                Event::Found { visit, source, all_pets, result: result.map_err(|e| format!("{e:#}")) }
            });
        }
    }

    fn install(&mut self, pet: RemotePet) {
        let id = pet.installed_id();
        self.installing.insert(id.clone());
        self.message = None;
        self.spawn(move || {
            let result = pet.install().map(|p| p.name).map_err(|e| format!("{e:#}"));
            Event::Installed(id, result)
        });
    }

    fn visit(&mut self, url: String) {
        self.message = None;
        self.spawn(move || {
            // This can last until the browser is closed.
            let status = Command::new("xdg-open")
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            Event::Visited(match status {
                Ok(status) if status.success() => Ok(()),
                Ok(_) => Err(format!("cannot open {url}")),
                Err(e) => Err(format!("cannot open {url}: xdg-open: {e}")),
            })
        });
    }

    /// Handles finished work. Returns true if a pet was installed.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut installed = false;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Collections(source, found) => {
                    self.collections.insert(source, Some(found));
                }
                Event::Shelf(source, id, found) => {
                    self.shelves.insert((source, id), Some(found));
                }
                Event::Found { visit, source, all_pets, result } => {
                    let current = visit == self.thumbs.visit();
                    if all_pets && let Ok(page) = &result {
                        if current {
                            self.totals.insert(source, page.total);
                        } else {
                            self.totals.entry(source).or_insert(page.total);
                        }
                    }
                    if current
                        && let Some(s) = self.sections.iter_mut().find(|s| s.source == source)
                    {
                        s.results = Some(result);
                    }
                }
                Event::Thumb(_, id, Some(image)) => {
                    let thumb = Thumb::Loaded(texture(ctx, &id, &image));
                    self.thumbs.images.insert(id, thumb);
                }
                Event::Thumb(visit, id, None) => {
                    if matches!(self.thumbs.images.get(&id), Some(Thumb::Loading(wanted)) if *wanted == visit)
                    {
                        self.thumbs.images.insert(id, Thumb::Failed(visit));
                    }
                }
                Event::Installed(id, result) => {
                    self.installing.remove(&id);
                    installed |= result.is_ok();
                    self.message = Some(result);
                }
                Event::Visited(result) => {
                    if let Err(e) = result {
                        self.message = Some(Err(e));
                    }
                }
            }
        }
        installed
    }

    fn navigation(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = ui
            .horizontal(|ui| {
                let label = "Show as list of shelves";
                let trailing = text_width(ui, label, egui::TextStyle::Body)
                    + SWITCH_SIZE.x
                    + 2.0 * ui.spacing().item_spacing.x;
                let submitted = search_box(
                    ui,
                    &mut self.global_query,
                    "Search all galleries",
                    "Search",
                    matches!(self.view, View::Search(..)),
                    trailing,
                );
                let mut show = self.show_shelves;
                if ui
                    .add(egui::Label::new(label).extend().selectable(false).sense(Sense::click()))
                    .clicked()
                {
                    show = !show;
                }
                switch(ui, label, &mut show);
                if show != self.show_shelves {
                    return Some(Action::SetShelves(show));
                }
                if !submitted {
                    return None;
                }
                let query = self.global_query.trim();
                if !query.is_empty() {
                    Some(Action::Open(View::Search(None, query.to_owned()), 0))
                } else if matches!(self.view, View::Search(..)) {
                    Some(self.back_to_browse())
                } else {
                    None
                }
            })
            .inner;
        let current = self.browse().source;
        ui.horizontal_wrapped(|ui| {
            for source in &self.sources {
                if ui.selectable_label(*source == current, source.name()).clicked() {
                    let browse = Browse { source: *source, collection: None, query: String::new() };
                    action = Some(Action::Open(View::Pets(browse), 0));
                }
            }
        });
        action
    }

    fn rail(&mut self, ui: &mut Ui) -> Option<Action> {
        let Browse { source, collection, .. } = self.browse();
        let source = *source;
        let selected = collection.as_ref().map(|(id, _)| id.clone());
        let mut action = None;
        ui.label(RichText::new("Collections").strong());
        egui::ScrollArea::vertical()
            .id_salt(("collections", source))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if collection_row(
                    ui,
                    "all-pets",
                    "All pets",
                    self.totals.get(&source).copied(),
                    selected.is_none(),
                    |ui, rect| catalog_icon(ui, rect),
                ) {
                    let browse = Browse { source, collection: None, query: String::new() };
                    action = Some(Action::Open(View::Pets(browse), 0));
                }

                let found = self.collections.get(&source).and_then(Option::as_ref);
                match loaded(ui, "Loading collections…", found) {
                    Ok(groups) => {
                        for group in groups {
                            let is_selected = selected.as_ref() == Some(&group.id);
                            if collection_row(
                                ui,
                                ("collection", &group.id),
                                &group.name,
                                group.count,
                                is_selected,
                                |ui, rect| {
                                    self.thumbs.preview(ui, rect.shrink(3.0), group.cover.as_ref());
                                },
                            ) {
                                let browse = Browse {
                                    source,
                                    collection: Some((group.id.clone(), group.name.clone())),
                                    query: String::new(),
                                };
                                action = Some(Action::Open(View::Pets(browse), 0));
                            }
                        }
                    }
                    Err(true) => action = Some(Action::RetryCollections(source)),
                    Err(false) => {}
                }
            });
        action
    }

    fn heading(&mut self, ui: &mut Ui) -> Option<Action> {
        match &self.view {
            View::Pets(browse) => {
                let title = browse.collection.as_ref().map_or("All pets", |(_, name)| name);
                wrapped(ui, RichText::new(title).strong().size(16.0));
                if browse.collection.is_none() {
                    wrapped(ui, weak(browse.source.about()));
                }
                let submitted = ui
                    .horizontal(|ui| {
                        search_box(
                            ui,
                            &mut self.local_query,
                            "Find pets",
                            "Find",
                            !browse.query.is_empty(),
                            0.0,
                        )
                    })
                    .inner;
                if submitted && (self.local_query.trim() != browse.query || self.page > 0) {
                    let query = self.local_query.trim();
                    let mut browse = browse.clone();
                    browse.query = query.to_owned();
                    return Some(Action::Open(View::Pets(browse), 0));
                }
                if !browse.query.is_empty()
                    && let Some(total) = self.total()
                {
                    ui.label(weak(&format!("{} found", count(total))));
                }
            }
            View::Search(scope, query) => {
                let mut action = None;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("‹ Back").clicked() {
                        action = Some(self.back_to_browse());
                    }
                    if scope.is_some() && ui.button("All galleries").clicked() {
                        action = Some(Action::Open(View::Search(None, query.clone()), 0));
                    }
                });
                wrapped(ui, RichText::new(format!("Results for “{query}”")).strong().size(16.0));
                if let Some(source) = scope {
                    ui.label(weak(source.name()));
                }
                return action;
            }
        }
        None
    }

    /// The number of pets in the list on screen, if it is one that has pages.
    fn total(&self) -> Option<usize> {
        match (&self.view, &*self.sections) {
            (View::Search(None, _), _) => None,
            (_, [Section { results: Some(Ok(page)), .. }]) => Some(page.total),
            _ => None,
        }
    }

    fn page_buttons(&self, ui: &mut Ui, total: usize) -> Option<Action> {
        let mut action = None;
        let (at, pages) = (self.page, total.div_ceil(PAGE_SIZE).max(1));
        ui.horizontal(|ui| {
            if ui.add_enabled(at > 0, egui::Button::new("Previous")).clicked() {
                action = Some(Action::Open(self.view.clone(), at - 1));
            }
            if ui.add_enabled(at + 1 < pages, egui::Button::new("Next")).clicked() {
                action = Some(Action::Open(self.view.clone(), at + 1));
            }
            ui.label(format!("Page {} of {pages} · {}", at + 1, count(total)));
        });
        action
    }
}

/// Previews, downloaded once they scroll into view.
struct Thumbs {
    jobs: Sender<(u64, RemotePet)>,
    images: HashMap<String, Thumb>,
    /// Goes up each time the page shows something else, so that previews that
    /// are no longer wanted can be skipped.
    visit: Arc<AtomicU64>,
}

enum Thumb {
    /// Asked for during the visit with this number.
    Loading(u64),
    Loaded(egui::TextureHandle),
    /// Failed during the visit with this number. The next one tries again.
    Failed(u64),
}

impl Thumbs {
    fn new(ctx: &egui::Context, sender: &Sender<Event>) -> Self {
        let (jobs, queue) = mpsc::channel::<(u64, RemotePet)>();
        let queue = Arc::new(Mutex::new(queue));
        let visit = Arc::new(AtomicU64::new(0));
        for _ in 0..THUMB_THREADS {
            let (queue, visit) = (Arc::clone(&queue), Arc::clone(&visit));
            let (sender, ctx) = (sender.clone(), ctx.clone());
            thread::spawn(move || {
                loop {
                    let job = queue.lock().expect("no thread panics while waiting").recv();
                    let Ok((wanted, pet)) = job else { return };
                    if wanted != visit.load(Ordering::Relaxed) {
                        continue;
                    }
                    let image = load_thumb(&pet);
                    let _ = sender.send(Event::Thumb(wanted, pet.installed_id(), image));
                    ctx.request_repaint();
                }
            });
        }
        Self { jobs, images: HashMap::new(), visit }
    }

    fn visit(&self) -> u64 {
        self.visit.load(Ordering::Relaxed)
    }

    fn next_visit(&self) -> u64 {
        self.visit.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn show(&mut self, ui: &mut Ui, pet: &RemotePet, preview_size: Vec2) {
        let width = ui.available_width();
        let (panel, _) =
            ui.allocate_exact_size(Vec2::new(width, preview_size.y + 12.0), Sense::hover());
        if !ui.is_rect_visible(panel) {
            return;
        }
        ui.painter().rect_filled(panel, 8, ui.visuals().faint_bg_color);
        let rect = egui::Rect::from_center_size(
            panel.center(),
            Vec2::new(preview_size.x.min(width), preview_size.y),
        );
        self.preview(ui, rect, Some(pet));
    }

    fn preview(&mut self, ui: &mut Ui, rect: egui::Rect, pet: Option<&RemotePet>) {
        let Some(pet) = pet else {
            if rect.width() >= 64.0 {
                ui.put(rect, egui::Label::new(weak("No preview")).selectable(false));
            }
            return;
        };
        let (id, visit) = (pet.installed_id(), self.visit());
        match self.images.get(&id) {
            Some(Thumb::Loaded(texture)) => {
                let image = egui::Image::new(texture).maintain_aspect_ratio(true);
                ui.put(rect, image.fit_to_exact_size(rect.size()));
            }
            Some(Thumb::Failed(v)) if *v == visit => {
                if rect.width() >= 64.0 {
                    ui.put(rect, egui::Label::new(weak("No preview")).selectable(false));
                }
            }
            loading => {
                if !matches!(loading, Some(Thumb::Loading(v)) if *v == visit) {
                    let _ = self.jobs.send((visit, pet.clone()));
                    self.images.insert(id, Thumb::Loading(visit));
                }
                ui.put(rect, egui::Spinner::new());
            }
        }
    }
}

/// Downloads a preview and shrinks it to one small frame.
fn load_thumb(pet: &RemotePet) -> Option<RgbaImage> {
    let bytes = pet.fetch_thumb().ok()?;
    if pet.thumb_is_sheet {
        let (width, height) = pets::dimensions(&bytes).ok()?;
        let rows = height / CELL_H;
        let known = width == COLUMNS * CELL_W && [ROWS_V1, ROWS_V2].contains(&rows);
        let sheet = pets::decode(&bytes, 64 * 1024 * 1024).ok().filter(|_| known)?;
        return Some(pets::make_thumbnail(&sheet, &Layout::codex(rows)));
    }
    let mut image = pets::decode(&bytes, 32 * 1024 * 1024).ok()?;
    if pet.source == SourceId::Petdex && image.dimensions() == (80, 80) {
        // Petdex pads its square previews with black bars at the sides.
        image = imageops::crop_imm(&image, 3, 0, 74, 80).to_image();
    }
    let scale = (120.0 / image.width().max(image.height()) as f32).min(1.0);
    let size = |side: u32| ((side as f32 * scale) as u32).max(1);
    let (w, h) = (size(image.width()), size(image.height()));
    Some(imageops::resize(&image, w, h, imageops::FilterType::Triangle))
}

impl Settings {
    pub fn get_page(&mut self, ui: &mut Ui) {
        let enabled = &self.config.installer.sources;
        let sources: Vec<_> =
            SourceId::GALLERIES.into_iter().filter(|s| enabled.contains(s)).collect();
        let Some(first) = sources.first().copied() else {
            ui.heading("Every gallery is turned off");
            ui.label("Turn some on under General, Pet installer.");
            return;
        };
        if self.gallery.sources != sources {
            self.gallery.sources = sources;
            let source = self.gallery.browse().source;
            let source = if self.gallery.sources.contains(&source) { source } else { first };
            self.gallery
                .open(View::Pets(Browse { source, collection: None, query: String::new() }), 0);
        }

        let shelves_visible = self.gallery.shelves_visible();
        if shelves_visible {
            self.gallery.load_shelves();
        }
        let mut action = self.gallery.navigation(ui);
        ui.separator();
        let rail_width = (ui.available_width() * 0.39).clamp(150.0, 216.0);
        let rail = egui::Panel::left("gallery-collections")
            .exact_size(rail_width)
            .resizable(false)
            .show(ui, |ui| self.gallery.rail(ui));
        action = action.or(rail.inner);

        egui::CentralPanel::default().show(ui, |ui| {
            action = action.take().or(self.gallery.heading(ui));
            match &self.gallery.message {
                Some(Ok(name)) => {
                    ui.colored_label(ACCENT, format!("{name} is yours! Find them under My Pets."));
                }
                Some(Err(e)) => wrapped(ui, RichText::new(e).color(ui.visuals().error_fg_color)),
                None => {}
            }
            let total = self.gallery.total().filter(|&n| !shelves_visible && n > PAGE_SIZE);
            let bottom = if total.is_some() { 34.0 } else { 0.0 };
            egui::ScrollArea::vertical()
                // Each result list keeps its position, including when leaving global search.
                .id_salt((&self.gallery.view, self.gallery.page, shelves_visible))
                .auto_shrink([false, false])
                .max_height((ui.available_height() - bottom).max(0.0))
                .show(ui, |ui| action = action.take().or(self.gallery_contents(ui)));
            if let Some(total) = total {
                action = action.take().or(self.gallery.page_buttons(ui, total));
            }
        });

        match action {
            Some(Action::Open(view, page)) => self.gallery.open(view, page),
            Some(Action::RetryPets) => self.gallery.load_pets(),
            Some(Action::RetryCollections(source)) => self.gallery.load_collections(source),
            Some(Action::RetryShelf(source, id)) => self.gallery.load_shelf(source, id),
            Some(Action::ShowMoreShelves) => {
                self.gallery.shelf_limit += SHELVES_PER_BATCH;
                ui.ctx().request_repaint();
            }
            Some(Action::SetShelves(show)) => self.gallery.set_shelves(show),
            Some(Action::Install(pet)) => self.gallery.install(pet),
            Some(Action::Use(id)) => self.select_pet(&id),
            Some(Action::Visit(url)) => self.gallery.visit(url),
            None => {}
        }
    }

    fn gallery_contents(&mut self, ui: &mut Ui) -> Option<Action> {
        let shelves_visible = self.gallery.shelves_visible();
        let Gallery {
            view, sections, thumbs, installing, collections, shelves, shelf_limit, ..
        } = &mut self.gallery;
        let mut action = None;
        let status = |id: &str| {
            if installing.contains(id) {
                Status::Installing
            } else if self.config.pet == id {
                Status::Active
            } else if self.installed.iter().any(|p| p.id == id) {
                Status::Installed
            } else {
                Status::New
            }
        };
        if shelves_visible && let View::Pets(browse) = view {
            let source = browse.source;
            let found = collections.get(&source).and_then(Option::as_ref);
            let groups = match loaded(ui, "Loading collections…", found) {
                Ok(groups) => groups,
                Err(retry) => return retry.then_some(Action::RetryCollections(source)),
            };
            let mut groups = groups.iter().filter(|group| group.count != Some(0)).peekable();
            if groups.peek().is_none() {
                ui.label("This gallery has no collections.");
            }
            for group in groups.by_ref().take(*shelf_limit) {
                let preview = shelves.get(&(source, group.id.clone())).and_then(Option::as_ref);
                action = shelf(ui, source, group, preview, thumbs, &status).or(action);
            }
            if groups.next().is_some() && ui.button("Show more shelves").clicked() {
                action = Some(Action::ShowMoreShelves);
            }
            return action;
        }
        for section in sections {
            let mut shown = PAGE_SIZE;
            if let View::Search(None, query) = view {
                shown = PREVIEW_ROWS * columns(ui);
                let total = match &section.results {
                    Some(Ok(page)) => page.total,
                    _ => 0,
                };
                ui.horizontal(|ui| {
                    // As tall as the button, so that the text lines up with it.
                    ui.set_min_height(28.0);
                    ui.label(RichText::new(section.source.name()).strong().size(16.0));
                    if total > 0 {
                        ui.label(weak(&count(total)));
                    }
                    if total > shown && ui.button("Show all").clicked() {
                        let view = View::Search(Some(section.source), query.clone());
                        action = Some(Action::Open(view, 0));
                    }
                });
            }
            match loaded(ui, "Looking for pets…", section.results.as_ref()) {
                Ok(page) if page.pets.is_empty() => {
                    ui.label("No pets found.");
                    if let View::Pets(browse) = view
                        && !browse.query.is_empty()
                        && ui.button("Search all galleries").clicked()
                    {
                        action = Some(Action::Open(View::Search(None, browse.query.clone()), 0));
                    }
                }
                Ok(page) => {
                    tiles(ui, &page.pets[..page.pets.len().min(shown)], |ui, width, pet| {
                        if let Some(a) =
                            pet_tile(ui, width, SPRITE, thumbs, pet, status(&pet.installed_id()))
                        {
                            action = Some(a);
                        }
                    });
                }
                Err(retry) => action = retry.then_some(Action::RetryPets).or(action),
            }
            ui.add_space(8.0);
        }
        action
    }
}

fn count(pets: usize) -> String {
    let digits = pets.to_string();
    let mut label = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            label.push(',');
        }
        label.push(digit);
    }
    label.push_str(if pets == 1 { " pet" } else { " pets" });
    label
}

fn text_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    ui.painter().layout_no_wrap(text.into(), font, ui.visuals().text_color()).size().x
}

/// Returns true when the query is submitted or cleared.
fn search_box(
    ui: &mut Ui,
    query: &mut String,
    hint: &str,
    submit: &str,
    clear: bool,
    trailing: f32,
) -> bool {
    let button_space = |text: &str| {
        text_width(ui, text, egui::TextStyle::Button)
            + 2.0 * ui.spacing().button_padding.x
            + ui.spacing().item_spacing.x
            + 2.0
    };
    let reserved =
        trailing + button_space(submit) + if clear { button_space("Clear") } else { 0.0 };
    let field = ui.add(
        egui::TextEdit::singleline(query)
            .hint_text(hint)
            .desired_width((ui.available_width() - reserved).clamp(40.0, 320.0)),
    );
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let submitted = ui.button(submit).clicked() || enter;
    if clear && ui.button("Clear").clicked() {
        query.clear();
        field.request_focus();
        return true;
    }
    submitted
}

fn shelf(
    ui: &mut Ui,
    source: SourceId,
    group: &Collection,
    preview: Option<&Result<Page, String>>,
    thumbs: &mut Thumbs,
    status: impl Fn(&str) -> Status,
) -> Option<Action> {
    ui.push_id(("shelf", source, &group.id), |ui| {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            wrapped(ui, RichText::new(&group.name).strong());
            let total = group.count.or_else(|| Some(preview?.as_ref().ok()?.total));
            if let Some(total) = total {
                ui.label(weak(&count(total)));
            }
            if ui.button("Open collection").clicked() {
                let browse = Browse {
                    source,
                    collection: Some((group.id.clone(), group.name.clone())),
                    query: String::new(),
                };
                action = Some(Action::Open(View::Pets(browse), 0));
            }
        });
        match loaded(ui, "Loading pets…", preview) {
            Ok(page) if page.pets.is_empty() => {
                ui.label("No pets found.");
            }
            Ok(page) => {
                let tile_width = SHELF_TILE.min(ui.available_width());
                egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        for pet in &page.pets {
                            let pet_action = pet_tile(
                                ui,
                                tile_width,
                                SHELF_SPRITE,
                                thumbs,
                                pet,
                                status(&pet.installed_id()),
                            );
                            action = pet_action.or(action.take());
                        }
                    });
                });
            }
            Err(true) => action = Some(Action::RetryShelf(source, group.id.clone())),
            Err(false) => {
                if preview.is_none() {
                    ui.add_space(SHELF_SPRITE.y + 36.0);
                }
            }
        }
        ui.separator();
        action
    })
    .inner
}

/// Returns what was loaded. Until then, shows that it is on its way or why it
/// failed, and returns whether "Try again" was clicked.
fn loaded<'a, T>(
    ui: &mut Ui,
    waiting: &str,
    result: Option<&'a Result<T, String>>,
) -> Result<&'a T, bool> {
    match result {
        Some(Ok(found)) => Ok(found),
        Some(Err(e)) => {
            wrapped(ui, RichText::new(e).color(ui.visuals().error_fg_color));
            Err(ui.button("Try again").clicked())
        }
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(waiting);
            });
            Err(false)
        }
    }
}

/// How many tiles fit next to each other.
fn columns(ui: &Ui) -> usize {
    let gap = ui.spacing().item_spacing.x;
    ((ui.available_width() + gap) / (TILE + gap)).max(1.0) as usize
}

fn tiles<T>(ui: &mut Ui, items: &[T], mut tile: impl FnMut(&mut Ui, f32, &T)) {
    let columns = columns(ui);
    let gap = ui.spacing().item_spacing.x;
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for row in items.chunks(columns) {
        ui.horizontal_top(|ui| {
            for item in row {
                tile(ui, width, item);
            }
        });
    }
}

/// The same cover, name and count layout is used for every row, including All pets.
fn collection_row(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    name: &str,
    total: Option<usize>,
    selected: bool,
    cover: impl FnOnce(&mut Ui, egui::Rect),
) -> bool {
    let builder = egui::UiBuilder::new().id_salt(id).sense(Sense::click());
    let row = ui.scope_builder(builder, |ui| {
        let response = ui.response();
        let fill = if selected {
            ui.visuals().faint_bg_color.lerp_to_gamma(ACCENT, 0.19)
        } else if response.hovered() || response.has_focus() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            egui::Color32::TRANSPARENT
        };
        let border =
            if selected || response.has_focus() { ACCENT } else { egui::Color32::TRANSPARENT };
        egui::Frame::new()
            .corner_radius(8)
            .inner_margin(4)
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, border))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                    if ui.is_rect_visible(rect) {
                        ui.painter().rect_filled(rect, 6, ui.visuals().faint_bg_color);
                        cover(ui, rect);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(
                            egui::Label::new(RichText::new(name).strong()).wrap().selectable(false),
                        );
                        if let Some(total) = total {
                            ui.add(egui::Label::new(weak(&count(total))).wrap().selectable(false));
                        }
                    });
                });
            });
    });
    let response = row.response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    response.clicked()
}

fn catalog_icon(ui: &Ui, rect: egui::Rect) {
    let start = rect.center() - Vec2::splat(7.0);
    for row in 0..3 {
        for col in 0..3 {
            let tile = egui::Rect::from_min_size(
                start + Vec2::new(col as f32, row as f32) * 5.0,
                Vec2::splat(4.0),
            );
            ui.painter().rect_filled(tile, 1, ACCENT);
        }
    }
}

fn sprite_name(name: &str) -> egui::Label {
    egui::Label::new(RichText::new(name).strong()).wrap().halign(Align::Center)
}

enum Status {
    New,
    Installing,
    Installed,
    Active,
}

fn pet_tile(
    ui: &mut Ui,
    width: f32,
    preview_size: Vec2,
    thumbs: &mut Thumbs,
    pet: &RemotePet,
    status: Status,
) -> Option<Action> {
    let page = pet.web_page();
    let actions = 54.0 + if page.is_some() { 30.0 + ui.spacing().item_spacing.x } else { 0.0 };
    let mut action = None;
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        egui::Layout::top_down(Align::Center),
        |ui| {
            ui.set_width(width);
            thumbs.show(ui, pet, preview_size);
            let name = ui.add(sprite_name(&pet.name));
            let mut about = pet.description.clone();
            if !pet.author.is_empty() {
                about = format!("{about}\nby {}", pet.author);
            }
            name.on_hover_text(about.trim());
            ui.allocate_ui_with_layout(
                Vec2::new(actions, 26.0),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    let size = Vec2::new(54.0, 26.0);
                    match status {
                        Status::New => {
                            if ui.add_sized(size, egui::Button::new("Get")).clicked() {
                                action = Some(Action::Install(pet.clone()));
                            }
                        }
                        Status::Installing => {
                            ui.add_sized(size, egui::Spinner::new());
                        }
                        Status::Installed => {
                            if ui.add_sized(size, egui::Button::new("Use")).clicked() {
                                action = Some(Action::Use(pet.installed_id()));
                            }
                        }
                        Status::Active => {
                            let label = egui::Label::new(RichText::new("Active").color(ACCENT));
                            ui.add_sized(size, label);
                        }
                    }
                    if let Some(page) = page
                        && web_button(ui, pet.source)
                    {
                        action = Some(Action::Visit(page));
                    }
                },
            );
        },
    );
    action
}

/// Returns true if it was clicked.
fn web_button(ui: &mut Ui, source: SourceId) -> bool {
    let hint = match source {
        SourceId::Openpets => "Open the OpenPets gallery in your browser. It has no page per pet.",
        _ => "Open in your browser",
    };
    // The default padding does not leave room for the icon.
    ui.spacing_mut().button_padding.x = 4.0;
    let button = ui.add_sized([30.0, 26.0], egui::Button::new("🌐")).on_hover_text(hint);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, hint));
    button.clicked()
}
