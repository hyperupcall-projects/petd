//! The settings pages.

use crate::{
    anim::{Anim, CELL_H, CELL_W, COLUMNS, Mood, ROWS_V1, ROWS_V2},
    config::{Agent, Config, Theme},
    entries::Entry,
    integrations::{AgentId, HookStatus},
    ipc::{self, Request},
    pets,
    reminders::{self, Repeat},
    sources::SourceId,
};
use anyhow::Result;
use eframe::egui::{self, RichText, Slider, Ui, Vec2};

use super::{NewReminder, Repeats, Settings, Tab, widgets::*};

pub(super) fn information_page(ui: &mut Ui) {
    card(ui, "Sprite animations", |ui| {
        wrapped(
            ui,
            format!(
                "Codex sprite sheets use {COLUMNS} columns of {CELL_W} × {CELL_H} pixel frames. \
                 petd accepts PNG and WebP sheets with {ROWS_V1} or {ROWS_V2} rows and plays the \
                 nine shared animations below. Missing animation artwork falls back to idle."
            ),
        );
        egui::Grid::new("sprite_animations").num_columns(2).striped(true).show(ui, |ui| {
            ui.strong("Sprite track");
            ui.strong("When it plays");
            ui.end_row();
            for anim in Anim::ALL {
                ui.monospace(anim.name());
                wrapped(
                    ui,
                    match anim {
                        Anim::Idle => "Resting",
                        Anim::RunningRight => "Moving to the right",
                        Anim::RunningLeft => "Moving to the left",
                        Anim::Waving => "Greeting or reacting to a click",
                        Anim::Jumping => "Celebrating, reacting to a click, or giving a reminder",
                        Anim::Failed => "An agent hit an error",
                        Anim::Waiting => "An agent needs your input",
                        Anim::Running => "An agent is working while the pet stays in place",
                        Anim::Review => "An agent finished a task",
                    },
                );
                ui.end_row();
            }
        });
    });

    card(ui, "Moods", |ui| {
        wrapped(
            ui,
            "Right-click the pet to set a mood for up to three seconds. Approved web pages can \
             also request a mood. Pets can define their own mappings, and a mood is unavailable \
             when the active pet has no artwork for it.",
        );
        egui::Grid::new("mood_animations").num_columns(2).striped(true).show(ui, |ui| {
            ui.strong("Mood");
            ui.strong("Default sprite track");
            ui.end_row();
            for mood in Mood::ALL {
                ui.label(mood.label());
                if let Some(anim) = mood.default_animation() {
                    ui.monospace(anim.name());
                } else {
                    ui.label("Pet-defined");
                }
                ui.end_row();
            }
        });
    });
}

impl Settings {
    pub fn broken_page(&mut self, ui: &mut Ui, broken: &str) {
        ui.heading("Your settings can't be read");
        wrapped(ui, broken);
        ui.label("Fix the file and this window will pick it up, or start over.");
        if ui.button("Reset all settings").clicked() {
            self.broken = None;
            self.config = Config::default();
            let result = self.config.save();
            self.saved = self.config.clone();
            self.attempt(result.and_then(|()| super::reload_pet()));
        }
    }

    pub fn general_page(&mut self, ui: &mut Ui) {
        let config = &mut self.config;
        let (mut at_login, mut in_menu) = (self.at_login, self.in_menu);
        card(ui, "Appearance", |ui| {
            row(ui, "Theme", "How this window looks", |ui| {
                // Laid out from right to left.
                for (theme, label) in
                    [(Theme::Dark, "Dark"), (Theme::Light, "Light"), (Theme::System, "System")]
                {
                    ui.selectable_value(&mut config.theme, theme, label);
                }
            });
        });

        card(ui, "Pet", |ui| {
            row(ui, "Size", "", |ui| {
                ui.add(
                    Slider::new(&mut config.scale, 0.25..=2.0)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                        .custom_parser(|s| {
                            s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0)
                        }),
                );
            });
            switch_row(
                ui,
                "Cute reactions",
                "Hearts, jumps and greetings when you click the pet",
                &mut config.click_reactions,
            );
            switch_row(
                ui,
                "Speech bubbles",
                "Let the pet tell you things",
                &mut config.bubbles.enabled,
            );
            if config.bubbles.enabled {
                row(ui, "Bubbles stay for", "Urgent ones stay until you deal with them", |ui| {
                    ui.add(Slider::new(&mut config.bubbles.seconds, 2..=60).suffix(" s"));
                });
            }
            switch_row(
                ui,
                "Reduced motion",
                "Show still poses instead of animations",
                &mut config.reduced_motion,
            );
            switch_row(
                ui,
                "Stay above fullscreen windows",
                "Also visible over videos and games",
                &mut config.above_fullscreen,
            );
        });

        card(ui, "Wandering", |ui| {
            switch_row(
                ui,
                "Wander around",
                "Take a walk along the screen when nothing is going on",
                &mut config.wander.enabled,
            );
            if config.wander.enabled {
                row(ui, "Speed", "", |ui| {
                    ui.add(Slider::new(&mut config.wander.speed, 10..=200).suffix(" px/s"));
                });
                row(ui, "Rest between walks", "", |ui| {
                    ui.add(
                        Slider::new(&mut config.wander.rest_seconds, 3..=600)
                            .logarithmic(true)
                            .suffix(" s"),
                    );
                });
            }
        });

        card(ui, "Features", |ui| {
            switch_row(
                ui,
                "System tray icon",
                "Show or hide the pet and open settings from the tray",
                &mut config.tray.enabled,
            );
            switch_row(
                ui,
                "Reminders",
                "Off means none go off; the ones you made are kept",
                &mut config.reminders.enabled,
            );
            switch_row(
                ui,
                "Pet installer",
                "Browse and download pets from online galleries",
                &mut config.installer.enabled,
            );
            if config.installer.enabled {
                ui.indent("sources", |ui| {
                    for source in SourceId::GALLERIES {
                        let mut on = config.installer.sources.contains(&source);
                        if switch_row(ui, source.name(), source.about(), &mut on) {
                            config.installer.sources = SourceId::ALL
                                .into_iter()
                                .filter(|s| {
                                    if *s == source {
                                        on
                                    } else {
                                        config.installer.sources.contains(s)
                                    }
                                })
                                .collect();
                        }
                    }
                });
            }
        });

        card(ui, "System", |ui| {
            switch_row(ui, "Start at login", "", &mut at_login);
            switch_row(
                ui,
                "Show in the app menu",
                "So you can find petd next to your other apps",
                &mut in_menu,
            );
        });
        if at_login != self.at_login {
            let result = Entry::Login.set(at_login);
            self.at_login = Entry::Login.exists();
            self.attempt(result);
        }
        if in_menu != self.in_menu {
            let result = Entry::AppMenu.set(in_menu);
            self.in_menu = Entry::AppMenu.exists();
            self.attempt(result);
        }
    }

    pub fn pets_page(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.heading("My Pets");
            if self.config.installer.enabled && ui.button("Pet Search").clicked() {
                self.tab = Tab::Get;
            }
        });
        for pet in self.installed.clone() {
            let current = pet.id == self.config.pet;
            boxed(ui, |ui| {
                ui.horizontal(|ui| {
                    let size = Vec2::new(66.0, 72.0);
                    match self.thumbnail(&ctx, &pet.id) {
                        Some(t) => ui.add(egui::Image::new(&t).fit_to_exact_size(size)),
                        None => ui.allocate_response(size, egui::Sense::hover()),
                    };
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 170.0).max(120.0));
                        ui.label(RichText::new(&pet.name).strong());
                        let from = if pet.author.is_empty() {
                            pet.source.clone()
                        } else {
                            format!("{} · by {}", pet.source, pet.author)
                        };
                        ui.label(weak(&from));
                        ui.add(egui::Label::new(weak(&pet.description)).truncate());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pet.id != pets::BUILTIN_ID && ui.button("Remove").clicked() {
                            let result = pets::remove(&pet.id);
                            if current && result.is_ok() {
                                self.select_pet(pets::BUILTIN_ID);
                            }
                            self.attempt(result);
                            self.refresh_pets();
                        }
                        if current {
                            ui.label(RichText::new("Active").color(ACCENT).strong());
                        } else if ui.button("Use").clicked() {
                            self.select_pet(&pet.id);
                        }
                    });
                });
            });
        }
    }

    pub fn reminders_page(&mut self, ui: &mut Ui) {
        if !self.config.reminders.enabled {
            ui.heading("Reminders are off");
            if ui.button("Turn them on").clicked() {
                self.config.reminders.enabled = true;
                self.save_now();
            }
            return;
        }
        card(ui, "New reminder", |ui| {
            let new = &mut self.new_reminder;
            row(ui, "Remind me to", "", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut new.text)
                        .hint_text("Drink some water")
                        .desired_width(200.0),
                );
            });
            row(ui, "When", "10m, 1h30m, 15:30 or 9am", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut new.when).hint_text("30m").desired_width(200.0),
                );
            });
            row(ui, "Repeat", "", |ui| {
                let label = |r| match r {
                    Repeats::Never => "Never",
                    Repeats::Interval => "After the same time again",
                    Repeats::Daily => "Every day",
                };
                egui::ComboBox::from_id_salt("repeat")
                    .width(200.0)
                    .selected_text(label(new.repeat))
                    .show_ui(ui, |ui| {
                        for r in [Repeats::Never, Repeats::Interval, Repeats::Daily] {
                            ui.selectable_value(&mut new.repeat, r, label(r));
                        }
                    });
            });
            let ready = self.running && !new.text.trim().is_empty() && !new.when.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Add reminder")).clicked() {
                let result = add_reminder(&self.new_reminder);
                if result.is_ok() {
                    self.new_reminder = NewReminder::default();
                }
                self.attempt(result);
                self.refresh_reminders();
            }
        });
        card(ui, "Upcoming", |ui| {
            if self.reminders.is_empty() {
                ui.label(if self.running { "Nothing yet." } else { "Start your pet to see them." });
            }
            for reminder in self.reminders.clone() {
                let when = match reminder.repeat {
                    None => reminders::describe(reminder.due),
                    Some(Repeat::Daily) => {
                        format!("{}, every day", reminders::describe(reminder.due))
                    }
                    Some(Repeat::Every(s)) => {
                        format!("{}, every {} min", reminders::describe(reminder.due), s / 60)
                    }
                };
                row(ui, &reminder.text, &when, |ui| {
                    if ui.button("Remove").clicked() {
                        let result = ipc::call(&Request::RemoveReminder { id: reminder.id });
                        self.attempt(result.map(drop));
                        self.refresh_reminders();
                    }
                });
            }
        });
    }

    pub fn integrations_page(&mut self, ui: &mut Ui) {
        for agent in AgentId::ALL {
            self.agent_card(ui, agent);
        }
        let n = &mut self.config.integrations.notifications;
        card(ui, "Desktop notifications", |ui| {
            switch_row(ui, "Enabled", "Also send normal desktop notifications", &mut n.enabled);
            if n.enabled {
                ui.separator();
                switch_row(ui, "When an agent needs you", "", &mut n.on_needs_input);
                if n.on_needs_input {
                    switch_row(
                        ui,
                        "Keep those on screen",
                        "Until you answer or dismiss them",
                        &mut n.sticky_needs_input,
                    );
                }
                switch_row(ui, "When an agent is done", "", &mut n.on_done);
                switch_row(ui, "When an agent hits an error", "", &mut n.on_failed);
                switch_row(ui, "For reminders", "", &mut n.on_reminder);
                switch_row(ui, "Play a sound", "", &mut n.sound);
            }
        });
    }

    fn agent_card(&mut self, ui: &mut Ui, agent: AgentId) {
        let status = agent.status();
        let settings = match agent {
            AgentId::Claude => &mut self.config.integrations.claude,
            AgentId::Codex => &mut self.config.integrations.codex,
        };
        let mut enabled = settings.enabled;
        let mut change = None;
        card(ui, agent.name(), |ui| {
            let file = agent.hooks_file();
            let hint = format!("Adds hooks to {}", file.display());
            if switch_row(ui, "Enabled", &hint, &mut enabled) {
                change = Some(enabled);
            }
            let trouble = match (&status, settings.enabled) {
                (HookStatus::Unreadable(e), _) => Some(e.clone()),
                (HookStatus::Missing, true) => Some("The hooks are missing.".into()),
                (HookStatus::Outdated, true) => Some("The hooks are out of date.".into()),
                (HookStatus::Installed | HookStatus::Outdated, false) => {
                    Some("Hooks are still installed, but petd ignores them.".into())
                }
                _ => None,
            };
            if let Some(trouble) = trouble {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(trouble).color(ui.visuals().warn_fg_color));
                    if !matches!(status, HookStatus::Unreadable(_)) {
                        let label = if settings.enabled { "Repair" } else { "Clean up" };
                        if ui.button(label).clicked() {
                            change = Some(settings.enabled);
                        }
                    }
                });
            }
            if settings.enabled {
                if let Some(note) = agent.note() {
                    wrapped(ui, RichText::new(note).color(ui.visuals().warn_fg_color));
                }
                ui.separator();
                agent_settings(ui, settings, agent);
            }
        });
        if let Some(enabled) = change {
            let result = agent.set_enabled(&mut self.config, enabled);
            self.attempt(result);
            if self.problem.is_none() {
                self.save_now();
            }
        }
    }
}

fn agent_settings(ui: &mut Ui, agent: &mut Agent, id: AgentId) {
    switch_row(ui, "Show when it is working", "", &mut agent.show_working);
    switch_row(
        ui,
        "Tell me when it needs me",
        "Questions and permissions",
        &mut agent.announce_needs_input,
    );
    switch_row(ui, "Tell me when it is done", "", &mut agent.announce_done);
    if agent.announce_done {
        row(ui, "Only if it took at least", "", |ui| {
            ui.add(
                Slider::new(&mut agent.min_turn_seconds, 0..=600).logarithmic(true).suffix(" s"),
            );
        });
    }
    // Codex does not report failed turns.
    if id == AgentId::Claude {
        switch_row(ui, "Tell me when it hits an error", "", &mut agent.announce_failed);
    }
    switch_row(ui, "Show the project's name", "The folder name only", &mut agent.show_project);
}

fn add_reminder(new: &NewReminder) -> Result<()> {
    let due = reminders::parse_when(&new.when)?;
    let repeat = match new.repeat {
        Repeats::Never => None,
        Repeats::Interval => Some(Repeat::Every(reminders::parse_duration(&new.when)?)),
        Repeats::Daily => Some(Repeat::Daily),
    };
    ipc::call(&Request::Remind { text: new.text.clone(), due, repeat }).map(drop)
}
