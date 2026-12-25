//! Browsing and installing pets from the galleries.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
};

use crate::{
    anim::{CELL_H, CELL_W, COLUMNS, Layout, ROWS_V1, ROWS_V2},
    pets,
    sources::{PAGE_SIZE, Page, RemotePet, SourceId},
};
use eframe::egui::{self, RichText, Ui, Vec2};
use image::{RgbaImage, imageops};

use super::{Settings, widgets::*};

const THUMB_THREADS: usize = 6;
/// Width of a pet's tile, including its frame.
const TILE: f32 = 134.0;

enum Event {
    /// Results of the search with this number.
    Found(u64, Result<Page, String>),
    Thumb(String, Option<RgbaImage>),
    Installed(String, Result<String, String>),
}

pub struct Gallery {
    ctx: egui::Context,
    sender: Sender<Event>,
    events: Receiver<Event>,
    thumb_jobs: Sender<(u64, RemotePet)>,
    /// The number of the newest search, shared so that previews for old
    /// results can be skipped.
    search: Arc<Mutex<u64>>,

    source: Option<SourceId>,
    query: String,
    page: usize,
    results: Option<Result<Page, String>>,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    installing: HashSet<String>,
    message: Option<Result<String, String>>,
}

impl Gallery {
    pub fn new(ctx: egui::Context) -> Self {
        let (sender, events) = mpsc::channel();
        let (thumb_jobs, jobs) = mpsc::channel::<(u64, RemotePet)>();
        let jobs = Arc::new(Mutex::new(jobs));
        let search = Arc::new(Mutex::new(0));
        for _ in 0..THUMB_THREADS {
            let (jobs, search) = (Arc::clone(&jobs), Arc::clone(&search));
            let (sender, ctx) = (sender.clone(), ctx.clone());
            thread::spawn(move || {
                loop {
                    let job = jobs.lock().expect("no thread panics while waiting").recv();
                    let Ok((number, pet)) = job else { return };
                    if number != *search.lock().expect("never poisoned") {
                        continue;
                    }
                    let image = load_thumb(&pet);
                    let _ = sender.send(Event::Thumb(pet.installed_id(), image));
                    ctx.request_repaint();
                }
            });
        }
        Self {
            ctx,
            sender,
            events,
            thumb_jobs,
            search,
            source: None,
            query: String::new(),
            page: 0,
            results: None,
            thumbs: HashMap::new(),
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

    fn start_search(&mut self) {
        let Some(source) = self.source else { return };
        let number = {
            let mut search = self.search.lock().expect("never poisoned");
            *search += 1;
            *search
        };
        self.results = None;
        let (query, page) = (self.query.clone(), self.page);
        self.spawn(move || {
            Event::Found(number, source.search(&query, page).map_err(|e| format!("{e:#}")))
        });
    }

    fn install(&mut self, pet: &RemotePet) {
        let id = pet.installed_id();
        self.installing.insert(id.clone());
        self.message = None;
        let pet = pet.clone();
        self.spawn(move || {
            let result = pet.install().map(|p| p.name).map_err(|e| format!("{e:#}"));
            Event::Installed(id, result)
        });
    }

    /// Handles finished work. Returns true if a pet was installed.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut installed = false;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Found(number, results) => {
                    if number != *self.search.lock().expect("never poisoned") {
                        continue;
                    }
                    if let Ok(page) = &results {
                        for pet in &page.pets {
                            if !self.thumbs.contains_key(&pet.installed_id()) {
                                let _ = self.thumb_jobs.send((number, pet.clone()));
                            }
                        }
                    }
                    self.results = Some(results);
                }
                Event::Thumb(id, image) => {
                    let texture = image.map(|image| texture(ctx, &id, &image));
                    self.thumbs.insert(id, texture);
                }
                Event::Installed(id, result) => {
                    self.installing.remove(&id);
                    installed |= result.is_ok();
                    self.message = Some(result);
                }
            }
        }
        installed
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
        let sources = self.config.installer.sources.clone();
        if !self.gallery.source.is_some_and(|s| sources.contains(&s)) {
            self.gallery.source = sources.first().copied();
            self.gallery.page = 0;
            self.gallery.start_search();
        }
        let Some(source) = self.gallery.source else {
            ui.heading("Every gallery is turned off");
            ui.label("Turn some on under General, Pet installer.");
            return;
        };

        let mut search = false;
        ui.horizontal_wrapped(|ui| {
            for s in sources {
                if ui.selectable_label(s == source, s.name()).clicked() && s != source {
                    self.gallery.source = Some(s);
                    self.gallery.page = 0;
                    search = true;
                }
            }
        });
        ui.label(weak(source.about()));
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.gallery.query)
                    .hint_text("Search")
                    .desired_width((ui.available_width() - 90.0).min(320.0)),
            );
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Search").clicked() || enter {
                self.gallery.page = 0;
                search = true;
            }
        });
        match &self.gallery.message {
            Some(Ok(name)) => {
                ui.colored_label(ACCENT, format!("{name} is yours! Find them under Pets."));
            }
            Some(Err(e)) => wrapped(ui, RichText::new(e).color(ui.visuals().error_fg_color)),
            None => {}
        }

        let bottom = 34.0;
        let mut install = None;
        let mut select = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(ui.available_height() - bottom)
            .show(ui, |ui| match &self.gallery.results {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking for pets…");
                    });
                }
                Some(Err(e)) => {
                    wrapped(ui, RichText::new(e).color(ui.visuals().error_fg_color));
                    if ui.button("Try again").clicked() {
                        search = true;
                    }
                }
                Some(Ok(page)) if page.pets.is_empty() => {
                    ui.label("No pets found.");
                }
                Some(Ok(page)) => {
                    let gap = ui.spacing().item_spacing.x;
                    let columns = ((ui.available_width() + gap) / (TILE + gap)).max(1.0) as usize;
                    for row in page.pets.chunks(columns) {
                        ui.horizontal(|ui| {
                            for pet in row {
                                match self.pet_tile(ui, pet) {
                                    Some(Tile::Install) => install = Some(pet.clone()),
                                    Some(Tile::Use) => select = Some(pet.installed_id()),
                                    None => {}
                                }
                            }
                        });
                    }
                }
            });
        if let Some(pet) = install {
            self.gallery.install(&pet);
        }
        if let Some(id) = select {
            self.select_pet(&id);
        }

        if let Some(Ok(page)) = &self.gallery.results {
            let pages = page.total.div_ceil(PAGE_SIZE).max(1);
            ui.horizontal(|ui| {
                let at = self.gallery.page;
                if ui.add_enabled(at > 0, egui::Button::new("Previous")).clicked() {
                    self.gallery.page -= 1;
                    search = true;
                }
                if ui.add_enabled(at + 1 < pages, egui::Button::new("Next")).clicked() {
                    self.gallery.page += 1;
                    search = true;
                }
                ui.label(format!("Page {} of {pages} · {} pets", at + 1, page.total));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(weak("Pictures only, never code")).on_hover_text(
                        "petd decodes each picture and saves its own copy. \
                         Nothing it downloads is stored as is or run.",
                    );
                });
            });
        }
        if search {
            self.gallery.start_search();
        }
    }

    fn pet_tile(&self, ui: &mut Ui, pet: &RemotePet) -> Option<Tile> {
        let id = pet.installed_id();
        let mut clicked = None;
        egui::Frame::group(ui.style()).corner_radius(10).show(ui, |ui| {
            ui.set_width(TILE - 14.0);
            ui.vertical_centered(|ui| {
                let size = Vec2::new(83.0, 90.0);
                match self.gallery.thumbs.get(&id) {
                    Some(Some(t)) => ui.add(
                        egui::Image::new(t).maintain_aspect_ratio(true).fit_to_exact_size(size),
                    ),
                    Some(None) => ui.add_sized(size, egui::Label::new(weak("No preview"))),
                    None => ui.add_sized(size, egui::Spinner::new()),
                };
                let name = ui.add(egui::Label::new(RichText::new(&pet.name).strong()).truncate());
                let mut about = pet.description.clone();
                if !pet.author.is_empty() {
                    about = format!("{about}\nby {}", pet.author);
                }
                name.on_hover_text(about.trim());
                if self.gallery.installing.contains(&id) {
                    ui.add_sized([0.0, 26.0], egui::Spinner::new());
                } else if self.config.pet == id {
                    ui.add_sized(
                        [0.0, 26.0],
                        egui::Label::new(RichText::new("Active").color(ACCENT)),
                    );
                } else if self.installed.iter().any(|p| p.id == id) {
                    if ui.button("Use").clicked() {
                        clicked = Some(Tile::Use);
                    }
                } else if ui.button("Get").clicked() {
                    clicked = Some(Tile::Install);
                }
            });
        });
        clicked
    }
}

enum Tile {
    Install,
    Use,
}
