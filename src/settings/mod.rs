//! The settings window. It edits the settings file and tells a running petd to
//! reload it, so changes apply immediately.

mod gallery;
mod pages;
mod theme;
mod widgets;

use std::{
    collections::HashMap,
    fs,
    time::{Duration, Instant, SystemTime},
};

use crate::{
    config::{Config, Theme},
    entries::Entry,
    ipc::{self, Request},
    paths,
    pets::{self, Manifest},
    reminders::Reminder,
};
use anyhow::{Result, anyhow};
use clap::ValueEnum;
use eframe::egui::{self, RichText};

use gallery::Gallery;

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Tab {
    General,
    Pets,
    Get,
    Reminders,
    Integrations,
    Information,
}

impl Tab {
    const ALL: [(Self, &str); 6] = [
        (Self::General, "General"),
        (Self::Pets, "My Pets"),
        (Self::Get, "Pet Search"),
        (Self::Reminders, "Reminders"),
        (Self::Integrations, "Integrations"),
        (Self::Information, "Information"),
    ];
}

struct Settings {
    tab: Tab,
    config: Config,
    /// What is on disk, to notice changes from either side.
    saved: Config,
    modified: Option<SystemTime>,
    save_at: Option<Instant>,
    /// Set when the settings file cannot be read; editing is blocked so that
    /// it is not overwritten.
    broken: Option<String>,
    /// The last thing that went wrong.
    problem: Option<String>,
    at_login: bool,
    in_menu: bool,
    running: bool,
    next_check: Instant,

    installed: Vec<Manifest>,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    gallery: Gallery,

    reminders: Vec<Reminder>,
    new_reminder: NewReminder,
}

#[derive(Default)]
struct NewReminder {
    text: String,
    when: String,
    repeat: Repeats,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Repeats {
    #[default]
    Never,
    Interval,
    Daily,
}

/// Shows the window until it is closed.
pub fn run(tab: Tab) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Matches petd.desktop, which has the icon.
            .with_app_id("petd")
            .with_inner_size([760.0, 600.0])
            .with_min_inner_size([560.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native(
        "petd settings",
        options,
        Box::new(move |cc| {
            widgets::set_style(&cc.egui_ctx);
            theme::follow_system(&cc.egui_ctx);
            Ok(Box::new(Settings::new(tab, &cc.egui_ctx)))
        }),
    )
    .map_err(|e| anyhow!("cannot open the settings window: {e}"))
}

fn modified() -> Option<SystemTime> {
    fs::metadata(paths::config_file()).and_then(|m| m.modified()).ok()
}

/// Tells the pet, if it is running, that settings changed.
fn reload_pet() -> Result<()> {
    if ipc::is_running() { ipc::call(&Request::Reload).map(drop) } else { Ok(()) }
}

impl Settings {
    fn new(tab: Tab, ctx: &egui::Context) -> Self {
        let (config, broken) = match Config::load() {
            Ok(config) => (config, None),
            Err(e) => (Config::default(), Some(format!("{e:#}"))),
        };
        let mut settings = Self {
            tab,
            saved: config.clone(),
            config,
            modified: modified(),
            save_at: None,
            broken,
            problem: None,
            at_login: Entry::Login.exists(),
            in_menu: Entry::AppMenu.exists(),
            running: ipc::is_running(),
            next_check: Instant::now(),
            installed: pets::list(),
            thumbs: HashMap::new(),
            gallery: Gallery::new(ctx.clone()),
            reminders: Vec::new(),
            new_reminder: NewReminder::default(),
        };
        settings.refresh_reminders();
        settings.apply_theme(ctx);
        settings
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let theme = match self.config.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Light => egui::ThemePreference::Light,
            Theme::Dark => egui::ThemePreference::Dark,
        };
        if ctx.options(|options| options.theme_preference) != theme {
            ctx.set_theme(theme);
            ctx.request_repaint();
        }
    }

    /// Runs an action and shows what went wrong, if anything.
    fn attempt(&mut self, result: Result<()>) {
        self.problem = result.err().map(|e| format!("{e:#}"));
    }

    fn save_now(&mut self) {
        self.save_at = None;
        if self.config == self.saved || self.broken.is_some() {
            return;
        }
        let result = self.config.save();
        if result.is_ok() {
            self.saved = self.config.clone();
            self.modified = modified();
        }
        self.attempt(result.and_then(|()| reload_pet()));
    }

    fn refresh_reminders(&mut self) {
        self.reminders = ipc::call(&Request::Reminders)
            .ok()
            .and_then(|list| serde_json::from_value(list).ok())
            .unwrap_or_default();
    }

    fn select_pet(&mut self, id: &str) {
        self.config.pet = id.to_owned();
        self.save_now();
    }

    fn refresh_pets(&mut self) {
        self.installed = pets::list();
        self.thumbs.clear();
    }

    fn thumbnail(&mut self, ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
        let load = || {
            let image = pets::thumbnail(id).ok()?;
            Some(widgets::texture(ctx, id, &image))
        };
        self.thumbs.entry(id.to_owned()).or_insert_with(load).clone()
    }

    /// Looks for changes made outside this window, such as from the pet's menu.
    fn check_outside(&mut self) {
        self.running = ipc::is_running();
        if self.save_at.is_none() && modified() != self.modified {
            self.modified = modified();
            match Config::load() {
                Ok(config) => {
                    self.saved = config.clone();
                    self.config = config;
                    self.broken = None;
                }
                Err(e) => self.broken = Some(format!("{e:#}")),
            }
        }
        if self.tab == Tab::Reminders {
            self.refresh_reminders();
        }
    }
}

impl eframe::App for Settings {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        if now >= self.next_check {
            self.check_outside();
            self.next_check = now + Duration::from_secs(1);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.gallery.poll(&ctx) {
            self.refresh_pets();
        }

        egui::Panel::left("tabs").exact_size(164.0).resizable(false).show(ui, |ui| {
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                let pet = self.config.pet.clone();
                if let Some(texture) = self.thumbnail(&ctx, &pet) {
                    ui.add(egui::Image::new(&texture).fit_to_exact_size(egui::vec2(83.0, 90.0)));
                }
            });
            ui.add_space(10.0);
            for (tab, label) in Tab::ALL {
                if tab == Tab::Get && !self.config.installer.enabled {
                    continue;
                }
                if widgets::tab(ui, self.tab == tab, label).clicked() {
                    self.tab = tab;
                    self.problem = None;
                    self.next_check = now;
                }
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(broken) = self.broken.clone() {
                self.broken_page(ui, &broken);
                return;
            }
            if !self.running {
                widgets::notice(ui, |ui| {
                    ui.label("Your pet isn't running.");
                    if ui.button("Start it").clicked() {
                        let start = paths::own_binary()
                            .and_then(|petd| Ok(std::process::Command::new(petd).spawn()?));
                        self.attempt(start.map(drop));
                    }
                });
            }
            if let Some(problem) = self.problem.clone() {
                widgets::notice(ui, |ui| {
                    ui.label(RichText::new(problem).color(ui.visuals().error_fg_color));
                    if ui.button("OK").clicked() {
                        self.problem = None;
                    }
                });
            }
            match self.tab {
                Tab::Get if self.config.installer.enabled => self.get_page(ui),
                tab => {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match tab {
                        Tab::Pets => self.pets_page(ui),
                        Tab::Reminders => self.reminders_page(ui),
                        Tab::Integrations => self.integrations_page(ui),
                        Tab::Information => pages::information_page(ui),
                        Tab::General | Tab::Get => self.general_page(ui),
                    });
                }
            }
        });

        self.apply_theme(&ctx);

        // Wait for a pause so that dragging a slider does not write every step.
        if self.config != self.saved && self.save_at.is_none() {
            self.save_at = Some(now + Duration::from_millis(150));
        }
        if let Some(at) = self.save_at {
            if now >= at {
                self.save_now();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.save_now();
    }
}
