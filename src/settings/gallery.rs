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
use eframe::egui::{self, RichText, Sense, Ui, Vec2};
use image::{RgbaImage, imageops};

use super::{Settings, widgets::*};

const THUMB_THREADS: usize = 6;
/// Width of a tile, including its frame.
const TILE: f32 = 134.0;
/// Rows shown for each gallery when searching all of them.
const PREVIEW_ROWS: usize = 2;

enum Event {
    Collections(SourceId, Result<Vec<Collection>, String>),
    /// Pets for the visit with this number.
    Found(u64, SourceId, Result<Page, String>),
    Thumb(String, Option<RgbaImage>),
    Installed(String, Result<String, String>),
    /// The web browser was asked to open a page.
    Visited(Result<(), String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum View {
    /// A gallery's collections.
    Collections(SourceId),
    /// The pets in a collection, given as (id, name), or all of a gallery's.
    Pets(SourceId, Option<(String, String)>),
    /// Search results from one gallery, or from all of them.
    Search(Option<SourceId>, String),
}

/// One gallery's share of the pets on screen.
struct Section {
    source: SourceId,
    /// `None` while loading.
    results: Option<Result<Page, String>>,
}

pub struct Gallery {
    ctx: egui::Context,
    sender: Sender<Event>,
    events: Receiver<Event>,

    /// The galleries that are turned on.
    sources: Vec<SourceId>,
    view: View,
    page: usize,
    /// Where to go when leaving the search results.
    before_search: (View, usize),
    /// What is in the search field.
    query: String,

    /// Kept while the window is open. `None` while loading.
    collections: HashMap<SourceId, Option<Result<Vec<Collection>, String>>>,
    sections: Vec<Section>,
    thumbs: Thumbs,
    installing: HashSet<String>,
    message: Option<Result<String, String>>,
}

/// Something that was clicked.
enum Action {
    Open(View, usize),
    Retry,
    Install(RemotePet),
    Use(String),
    /// Open this address in the web browser.
    Visit(String),
}

impl Gallery {
    pub fn new(ctx: egui::Context) -> Self {
        let (sender, events) = mpsc::channel();
        let view = View::Collections(SourceId::GALLERIES[0]);
        Self {
            thumbs: Thumbs::new(&ctx, &sender),
            ctx,
            sender,
            events,
            // The page fills this in when it is first shown.
            sources: Vec::new(),
            before_search: (view.clone(), 0),
            view,
            page: 0,
            query: String::new(),
            collections: HashMap::new(),
            sections: Vec::new(),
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
        match (&self.view, &view) {
            (View::Search(..), View::Search(..)) => {}
            (_, View::Search(..)) => self.before_search = (self.view.clone(), self.page),
            _ => self.query.clear(),
        }
        self.view = view;
        self.page = page;
        self.message = None;
        self.load();
    }

    /// Fetches what the current view needs.
    fn load(&mut self) {
        let visit = self.thumbs.next_visit();
        self.sections.clear();
        let sources = match &self.view {
            View::Collections(source) => {
                let source = *source;
                if !matches!(self.collections.get(&source), Some(None | Some(Ok(_)))) {
                    self.collections.insert(source, None);
                    self.spawn(move || {
                        let found = source.collections().map_err(|e| format!("{e:#}"));
                        Event::Collections(source, found)
                    });
                }
                return;
            }
            View::Pets(source, _) | View::Search(Some(source), _) => vec![*source],
            View::Search(None, _) => self.sources.clone(),
        };
        for source in sources {
            self.sections.push(Section { source, results: None });
            let (view, page) = (self.view.clone(), self.page);
            self.spawn(move || {
                let found = match &view {
                    View::Pets(_, Some((id, _))) => source.collection(id, page),
                    View::Search(_, query) => source.search(query, page),
                    View::Pets(_, None) | View::Collections(_) => source.search("", page),
                };
                Event::Found(visit, source, found.map_err(|e| format!("{e:#}")))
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
                Event::Found(visit, source, results) => {
                    if visit == self.thumbs.visit()
                        && let Some(s) = self.sections.iter_mut().find(|s| s.source == source)
                    {
                        s.results = Some(results);
                    }
                }
                Event::Thumb(id, image) => {
                    let thumb = match image {
                        Some(image) => Thumb::Loaded(texture(ctx, &id, &image)),
                        None => Thumb::Failed(self.thumbs.visit()),
                    };
                    self.thumbs.images.insert(id, thumb);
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

    /// The search field, and the galleries to browse or to search in.
    fn navigation(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let scope = match &self.view {
            View::Search(scope, _) => *scope,
            _ => None,
        };
        ui.horizontal(|ui| {
            let hint = match scope {
                Some(source) => format!("Search {}", source.name()),
                None => "Search all galleries".into(),
            };
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(hint)
                    .desired_width((ui.available_width() - 90.0).min(320.0)),
            );
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Search").clicked() || enter {
                let query = self.query.trim();
                if !query.is_empty() {
                    action = Some(Action::Open(View::Search(scope, query.to_owned()), 0));
                } else if matches!(self.view, View::Search(..)) {
                    let (view, page) = self.before_search.clone();
                    action = Some(Action::Open(view, page));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if let View::Search(_, query) = &self.view {
                let scopes = self.sources.iter().map(|s| (Some(*s), s.name()));
                for (s, name) in [(None, "All galleries")].into_iter().chain(scopes) {
                    if ui.selectable_label(s == scope, name).clicked() && s != scope {
                        action = Some(Action::Open(View::Search(s, query.clone()), 0));
                    }
                }
                return;
            }
            for s in &self.sources {
                let selected =
                    matches!(&self.view, View::Collections(v) | View::Pets(v, _) if v == s);
                if ui.selectable_label(selected, s.name()).clicked() {
                    action = Some(Action::Open(View::Collections(*s), 0));
                }
            }
        });
        action
    }

    /// Says what is on screen, with the way back.
    fn heading(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let mut titled = |ui: &mut Ui, back: &str, to: (View, usize), title: &str| {
            ui.horizontal(|ui| {
                if ui.button(format!("⏴ {back}")).clicked() {
                    action = Some(Action::Open(to.0, to.1));
                }
                ui.add(egui::Label::new(RichText::new(title).strong().size(16.0)).truncate());
            });
        };
        match &self.view {
            View::Collections(source) => {
                wrapped(ui, weak(source.about()));
                if ui.button("Show all pets").clicked() {
                    action = Some(Action::Open(View::Pets(*source, None), 0));
                }
            }
            View::Pets(source, collection) => {
                let title = collection.as_ref().map_or("All pets", |(_, name)| name);
                titled(ui, source.name(), (View::Collections(*source), 0), title);
            }
            View::Search(_, query) => {
                titled(ui, "Back", self.before_search.clone(), &format!("Results for “{query}”"));
            }
        }
        action
    }

    /// The number of pets in the list on screen, if it is one that has pages.
    fn total(&self) -> Option<usize> {
        match (&self.view, &*self.sections) {
            (View::Search(None, _), _) => None,
            (_, [Section { results: Some(Ok(page)), .. }]) => Some(page.total),
            _ => None,
        }
    }

    fn footer(&self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            if let Some(total) = self.total() {
                let (at, pages) = (self.page, total.div_ceil(PAGE_SIZE).max(1));
                if ui.add_enabled(at > 0, egui::Button::new("Previous")).clicked() {
                    action = Some(Action::Open(self.view.clone(), at - 1));
                }
                if ui.add_enabled(at + 1 < pages, egui::Button::new("Next")).clicked() {
                    action = Some(Action::Open(self.view.clone(), at + 1));
                }
                ui.label(format!("Page {} of {pages} · {}", at + 1, count(total)));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(weak("Pictures only, never code")).on_hover_text(
                    "petd decodes each picture and saves its own copy. \
                     Nothing it downloads is stored as is or run.",
                );
            });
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
                    let _ = sender.send(Event::Thumb(pet.installed_id(), image));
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

    fn show(&mut self, ui: &mut Ui, pet: Option<&RemotePet>) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(83.0, 90.0), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let Some(pet) = pet else {
            ui.put(rect, egui::Label::new(weak("No preview")).selectable(false));
            return;
        };
        let (id, visit) = (pet.installed_id(), self.visit());
        match self.images.get(&id) {
            Some(Thumb::Loaded(texture)) => {
                let image = egui::Image::new(texture).maintain_aspect_ratio(true);
                ui.put(rect, image.fit_to_exact_size(rect.size()));
            }
            Some(Thumb::Failed(v)) if *v == visit => {
                ui.put(rect, egui::Label::new(weak("No preview")).selectable(false));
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
            self.gallery.open(View::Collections(first), 0);
        }

        let mut action = self.gallery.navigation(ui);
        action = self.gallery.heading(ui).or(action);
        match &self.gallery.message {
            Some(Ok(name)) => {
                ui.colored_label(ACCENT, format!("{name} is yours! Find them under Pets."));
            }
            Some(Err(e)) => wrapped(ui, RichText::new(e).color(ui.visuals().error_fg_color)),
            None => {}
        }
        let bottom = 34.0;
        egui::ScrollArea::vertical()
            // Each list keeps its own place, for when you come back to it.
            .id_salt((&self.gallery.view, self.gallery.page))
            .auto_shrink(false)
            .max_height(ui.available_height() - bottom)
            .show(ui, |ui| action = self.gallery_contents(ui).or(action.take()));
        action = self.gallery.footer(ui).or(action);

        match action {
            Some(Action::Open(view, page)) => self.gallery.open(view, page),
            Some(Action::Retry) => self.gallery.load(),
            Some(Action::Install(pet)) => self.gallery.install(pet),
            Some(Action::Use(id)) => self.select_pet(&id),
            Some(Action::Visit(url)) => self.gallery.visit(url),
            None => {}
        }
    }

    fn gallery_contents(&mut self, ui: &mut Ui) -> Option<Action> {
        let Gallery { view, collections, sections, thumbs, installing, .. } = &mut self.gallery;
        let mut action = None;
        if let View::Collections(source) = view {
            let found = collections.get(source).and_then(Option::as_ref);
            let found = match loaded(ui, "Looking for collections…", found) {
                Ok(found) => found,
                Err(retry) => return retry.then_some(Action::Retry),
            };
            tiles(ui, found, |ui, collection| {
                if collection_tile(ui, thumbs, collection) {
                    let id = (collection.id.clone(), collection.name.clone());
                    action = Some(Action::Open(View::Pets(*source, Some(id)), 0));
                }
            });
            return action;
        }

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
                }
                Ok(page) => {
                    tiles(ui, &page.pets[..page.pets.len().min(shown)], |ui, pet| {
                        if let Some(a) = pet_tile(ui, thumbs, pet, status(&pet.installed_id())) {
                            action = Some(a);
                        }
                    });
                }
                Err(retry) => action = retry.then_some(Action::Retry).or(action),
            }
            ui.add_space(8.0);
        }
        action
    }
}

fn count(pets: usize) -> String {
    if pets == 1 { "1 pet".into() } else { format!("{pets} pets") }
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

fn tiles<T>(ui: &mut Ui, items: &[T], mut tile: impl FnMut(&mut Ui, &T)) {
    for row in items.chunks(columns(ui)) {
        ui.horizontal(|ui| {
            for item in row {
                tile(ui, item);
            }
        });
    }
}

/// Returns true if the tile was clicked.
fn collection_tile(ui: &mut Ui, thumbs: &mut Thumbs, collection: &Collection) -> bool {
    let builder = egui::UiBuilder::new().id_salt(&collection.id).sense(Sense::click());
    let tile = ui.scope_builder(builder, |ui| {
        let mut frame = egui::Frame::group(ui.style()).corner_radius(10);
        if ui.response().hovered() {
            frame = frame.fill(ui.visuals().widgets.hovered.weak_bg_fill);
        }
        frame.show(ui, |ui| {
            ui.set_width(TILE - 14.0);
            ui.vertical_centered(|ui| {
                thumbs.show(ui, collection.cover.as_ref());
                let name = RichText::new(&collection.name).strong();
                ui.add(egui::Label::new(name).truncate().selectable(false));
                let count = collection.count.map(count).unwrap_or_default();
                ui.add(egui::Label::new(weak(&count)).selectable(false));
            });
        });
    });
    let response = tile.response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &collection.name));
    response.clicked()
}

enum Status {
    New,
    Installing,
    Installed,
    Active,
}

fn pet_tile(ui: &mut Ui, thumbs: &mut Thumbs, pet: &RemotePet, status: Status) -> Option<Action> {
    let mut action = None;
    egui::Frame::group(ui.style()).corner_radius(10).show(ui, |ui| {
        ui.set_width(TILE - 14.0);
        ui.vertical_centered(|ui| {
            thumbs.show(ui, Some(pet));
            let name = ui.add(egui::Label::new(RichText::new(&pet.name).strong()).truncate());
            let mut about = pet.description.clone();
            if !pet.author.is_empty() {
                about = format!("{about}\nby {}", pet.author);
            }
            name.on_hover_text(about.trim());
            ui.horizontal(|ui| {
                let page = pet.web_page();
                let gap = ui.spacing().item_spacing.x;
                let globe = if page.is_some() { 30.0 + gap } else { 0.0 };
                let size = Vec2::new(ui.available_width() - globe, 26.0);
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
            });
        });
    });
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
