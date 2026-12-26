//! The long-running process that owns the pet on screen.

mod bubble;
mod draw;
mod menu;
pub mod sprites;
mod surface;
mod text;
mod tray;
mod wayland;

use std::{
    fs,
    process::Child,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use smithay_client_toolkit::{
    compositor::{CompositorState, Region},
    output::OutputState,
    reexports::{
        calloop::{EventLoop, channel},
        calloop_wayland_source::WaylandSource,
    },
    registry::RegistryState,
    seat::{
        SeatState, pointer::cursor_shape::CursorShapeManager,
        relative_pointer::RelativePointerState,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface},
        xdg::{XdgPositioner, XdgShell, popup::Popup},
    },
    shm::{Shm, slot::SlotPool},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::xdg::shell::client::xdg_positioner;

use crate::{
    anim::{Anim, CELL_H, CELL_W, Emotion},
    config::{Agent, Config},
    integrations::notifications::{Notification, Notifier},
    ipc::{self, Call, Request},
    paths, pets,
    reminders::{self, Reminders},
    sessions::{Change, Sessions, Status, source_name},
};
use bubble::{Bubble, Message};
use menu::{Action, Menu};
use sprites::Sprites;
use surface::{Scaling, Surface};
use text::Text;
use tray::Tray;

/// Transparent space around the sprite where hearts can float, in logical
/// pixels.
const HEADROOM: u32 = 40;
const MARGIN: u32 = 14;
const WALK_TICK: Duration = Duration::from_millis(16);
const HEART_TICK: Duration = Duration::from_millis(33);
const HEART_LIFE: f32 = 1.3;
/// How often we compare reminders with the wall clock. Timers do not advance
/// while the computer sleeps, so we cannot simply sleep until one is due.
const CLOCK_TICK: Duration = Duration::from_secs(15);
const EMOTION_DURATION: Duration = Duration::from_secs(3);
const BROWSER_EMOTION_COOLDOWN: Duration = Duration::from_secs(10);

/// The pet starts this far from the right edge, because notifications pop up in
/// the corner and would cover it.
const NOTIFICATION_ROOM: f64 = 420.0;

/// What survives a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Distance of the sprite from the left and bottom of the free area.
    position: Option<(f64, f64)>,
    output: Option<String>,
}

impl Saved {
    fn load() -> Self {
        let bytes = fs::read(paths::state_dir().join("state.json")).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn save(&self) {
        let result = serde_json::to_vec(self)
            .map_err(anyhow::Error::from)
            .and_then(|json| paths::write_atomic(&paths::state_dir().join("state.json"), &json));
        if let Err(e) = result {
            eprintln!("petd: cannot remember the pet's position: {e:#}");
        }
    }
}

struct PetSurface {
    layer: LayerSurface,
    surface: Surface,
    /// The animation whose outline is the current input region.
    region_for: Option<Anim>,
    margins: Option<(i32, i32)>,
}

/// The sprite animation being played.
struct Player {
    anim: Anim,
    frame: usize,
    next: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EmotionSource {
    Menu,
    Browser,
}

struct Expression {
    emotion: Emotion,
    anim: Anim,
    source: EmotionSource,
    until: Instant,
}

struct Heart {
    x: f32,
    drift: f32,
    size: f32,
    born: Instant,
}

/// A pressed mouse button that may turn into a drag.
struct Press {
    serial: u32,
    /// Total movement so far.
    moved: (f64, f64),
    dragging: bool,
    /// Where inside the sprite the pet was grabbed.
    grab: (f64, f64),
    /// Pointer position in the coordinates that span all screens.
    cursor: (f64, f64),
}

pub enum Input {
    Call(Call),
    Menu(Action),
}

pub struct App {
    // Wayland plumbing.
    qh: QueueHandle<App>,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    xdg_shell: XdgShell,
    shm: Shm,
    pool: SlotPool,
    scaling: Scaling,
    cursor_shapes: Option<CursorShapeManager>,
    relative_pointers: RelativePointerState,
    pointers: Vec<wayland::Pointer>,
    keyboards: Vec<(WlSeat, wayland_client::protocol::wl_keyboard::WlKeyboard)>,

    // What is on screen.
    output: Option<WlOutput>,
    /// Never shown; the compositor tells it how much space panels leave free.
    probe: Option<LayerSurface>,
    free_area: Option<(u32, u32)>,
    pet: Option<PetSurface>,
    bubble: Option<Bubble>,
    menu: Option<Menu>,

    // The pet.
    config: Config,
    sprites: Sprites,
    text: Option<Text>,
    /// Left and bottom of the sprite inside the free area.
    position: (f64, f64),
    saved: Saved,
    visible: bool,
    player: Player,
    one_shot: Option<(Anim, u32)>,
    expression: Option<Expression>,
    next_browser_emotion: Instant,
    facing_right: bool,
    hearts: Vec<Heart>,
    press: Option<Press>,
    walk_to: Option<f64>,
    next_walk: Instant,
    last_step: Instant,
    messages: Vec<Message>,
    dirty: bool,

    // The brain.
    sessions: Sessions,
    reminders: Reminders,
    next_clock: Instant,
    notifier: Notifier,
    /// The pet's face, for notifications.
    icon: String,
    tray: Option<Tray>,
    sender: channel::Sender<Input>,
    settings: Option<Child>,
    random: u64,
    quit: bool,
}

/// Runs the pet until it is told to quit.
pub fn run() -> Result<()> {
    // Nobody sees an error printed at login, so start anyway and let the pet
    // tell. A settings file with a mistake in it is never written to.
    let mut problems = Vec::new();
    let config = Config::load().unwrap_or_else(|e| {
        problems.push(("There's a mistake in my settings", format!("{e:#}")));
        Config::default()
    });
    let (reminders, problem) = Reminders::load_or_reset()?;
    problems.extend(problem.map(|text| ("I couldn't read my reminders", text)));
    let (sprites, problem) = load_sprites(&config.pet)?;
    problems.extend(problem.map(|text| ("That pet didn't work", text)));

    let connection = Connection::connect_to_env()
        .context("cannot connect to Wayland; petd needs a Wayland session")?;
    let (globals, mut queue) = registry_queue_init(&connection)?;
    let qh = queue.handle();
    let layer_shell = LayerShell::bind(&globals, &qh).context(
        "this desktop does not support wlr-layer-shell; KDE Plasma, Sway, Hyprland and niri do",
    )?;
    let shm = Shm::bind(&globals, &qh)?;

    let (sender, receiver) = channel::channel();
    let calls = sender.clone();
    ipc::serve(move |call| {
        let _ = calls.send(Input::Call(call));
    })?;

    let now = Instant::now();
    let saved = Saved::load();
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        layer_shell,
        xdg_shell: XdgShell::bind(&globals, &qh)?,
        pool: SlotPool::new(256 * 256 * 4, &shm)?,
        shm,
        scaling: Scaling::bind(&globals, &qh)
            .context("this desktop does not support wp_viewporter")?,
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        relative_pointers: RelativePointerState::bind(&globals, &qh),
        pointers: Vec::new(),
        keyboards: Vec::new(),
        qh,
        output: None,
        probe: None,
        free_area: None,
        pet: None,
        bubble: None,
        menu: None,
        config,
        sprites,
        text: None,
        position: (0.0, 0.0),
        saved,
        visible: true,
        player: Player { anim: Anim::Idle, frame: 0, next: now },
        one_shot: Some((Anim::Waving, 2)),
        expression: None,
        next_browser_emotion: now,
        facing_right: false,
        hearts: Vec::new(),
        press: None,
        walk_to: None,
        next_walk: now + Duration::from_secs(20),
        last_step: now,
        messages: Vec::new(),
        dirty: true,
        sessions: Sessions::default(),
        reminders,
        next_clock: now,
        notifier: Notifier::start(),
        icon: String::new(),
        tray: None,
        sender,
        settings: None,
        random: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64)
            | 1,
        quit: false,
    };
    // Learn the names and positions of the screens before placing the pet.
    queue.roundtrip(&mut app)?;
    for (title, text) in problems {
        eprintln!("petd: {text}");
        app.push_message(title, &text, true, None);
    }
    app.icon = write_icon(&app.sprites, &app.config.pet);
    app.sync_tray();
    app.place_on_output(app.preferred_output());

    let mut events: EventLoop<App> = EventLoop::try_new()?;
    let handle = events.handle();
    WaylandSource::new(connection, queue)
        .insert(handle.clone())
        .map_err(|e| anyhow::anyhow!("cannot watch the Wayland connection: {e}"))?;
    handle
        .insert_source(receiver, |event, _, app| {
            if let channel::Event::Msg(input) = event {
                app.handle(input);
            }
        })
        .map_err(|e| anyhow::anyhow!("cannot watch for requests: {e}"))?;

    while !app.quit {
        let wake = app.advance(Instant::now());
        let timeout = wake.saturating_duration_since(Instant::now());
        events.dispatch(Some(timeout), &mut app).context("lost the connection to the desktop")?;
    }
    app.remember_position();
    let _ = fs::remove_file(paths::socket());
    Ok(())
}

/// Loads a pet, falling back to the built-in one with an explanation.
fn load_sprites(id: &str) -> Result<(Sprites, Option<String>)> {
    match Sprites::load(id) {
        Ok(sprites) => Ok((sprites, None)),
        Err(e) => Ok((Sprites::load(pets::BUILTIN_ID)?, Some(format!("{e:#}")))),
    }
}

/// Saves the pet's face where the notification service can read it.
fn write_icon(sprites: &Sprites, id: &str) -> String {
    let path = paths::cache_dir().join(format!("icon-{}.png", crate::install::slug(id)));
    let mut png = std::io::Cursor::new(Vec::new());
    let written = sprites
        .icon(64)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(anyhow::Error::from)
        .and_then(|()| paths::write_atomic(&path, png.get_ref()));
    match written {
        Ok(()) => path.to_string_lossy().into_owned(),
        Err(_) => "face-smile".into(),
    }
}

impl App {
    // ---- Requests -------------------------------------------------------

    fn handle(&mut self, input: Input) {
        match input {
            Input::Menu(action) => self.act(action),
            Input::Call(call) => {
                let result = self.answer(&call.request);
                call.answer(result);
            }
        }
    }

    fn answer(&mut self, request: &Request) -> Result<Value> {
        let now = Instant::now();
        match request {
            Request::Event { event } => {
                let known = self.config.agent(&event.source);
                if known.is_some_and(|agent| !agent.enabled) {
                    return Ok(Value::Null);
                }
                if let Some(change) = self.sessions.apply(event.clone(), now) {
                    self.session_changed(&change);
                }
            }
            Request::Say { text } => self.say(text, ""),
            Request::React { anim } => self.one_shot = Some((*anim, 2)),
            Request::BrowserEmotion { emotion } => {
                return Ok(Value::Bool(self.express(*emotion, EmotionSource::Browser, now)));
            }
            Request::Reload => self.reload()?,
            Request::Show => self.act(Action::Show),
            Request::Hide => self.act(Action::Hide),
            Request::Quit => self.quit = true,
            Request::Status => return Ok(self.status()),
            Request::Remind { text, due, repeat } => {
                anyhow::ensure!(
                    self.config.reminders.enabled,
                    "reminders are turned off in settings"
                );
                self.next_clock = now;
                return Ok(serde_json::to_value(self.reminders.add(text, *due, *repeat)?)?);
            }
            Request::Reminders => return Ok(serde_json::to_value(self.reminders.list())?),
            Request::RemoveReminder { id } => self.reminders.remove(*id)?,
        }
        Ok(Value::Null)
    }

    fn status(&self) -> Value {
        json!({
            "pet": self.sprites.name,
            "visible": self.visible,
            "animation": self.player.anim,
            "emotion": self.expression.as_ref().map(|expression| expression.emotion),
            "status": self.overall(),
            "sessions": self.sessions.summaries(),
            "position": self.position,
            "free_area": self.free_area,
            "bubble": self.bubble.as_ref().map(|b| &b.message.title),
            "menu": self.menu.is_some(),
        })
    }

    fn act(&mut self, action: Action) {
        self.menu = None;
        match action {
            Action::Settings(tab) => self.open_settings(tab),
            Action::Emote(emotion) => {
                self.express(emotion, EmotionSource::Menu, Instant::now());
            }
            Action::ToggleWander => {
                let enabled = !self.config.wander.enabled;
                // Start from the file, which may have been edited by hand.
                let saved = Config::load().and_then(|mut config| {
                    config.wander.enabled = enabled;
                    config.save()
                });
                if let Err(e) = saved.and_then(|()| self.reload()) {
                    self.say("I couldn't save that", &format!("{e:#}"));
                }
                self.next_walk = Instant::now() + Duration::from_secs(1);
            }
            Action::RemindIn(minutes) => {
                let due = reminders::now() + i64::from(minutes) * 60;
                let label =
                    if minutes == 60 { "1 hour".into() } else { format!("{minutes} minutes") };
                match self.reminders.add(
                    &format!("{label} are up!").replace("hour are", "hour is"),
                    due,
                    None,
                ) {
                    Ok(_) => {
                        self.say("Got it!", &format!("I'll tell you {}.", reminders::describe(due)))
                    }
                    Err(e) => self.say("I couldn't save that", &format!("{e:#}")),
                }
                self.next_clock = Instant::now();
            }
            Action::Show => {
                self.visible = true;
                self.one_shot = Some((Anim::Waving, 2));
                self.place_on_output(self.preferred_output());
            }
            Action::Hide => {
                self.remember_position();
                self.visible = false;
                self.expression = None;
                self.take_down();
            }
            Action::Quit => self.quit = true,
        }
        self.sync_tray();
    }

    /// Opens the settings window. Wayland does not let us raise a window that
    /// is already open, so an existing one is replaced. It saves as you go.
    fn open_settings(&mut self, tab: &str) {
        if let Some(mut old) = self.settings.take() {
            let _ = old.kill();
            let _ = old.wait();
        }
        let child = paths::own_binary().and_then(|binary| {
            std::process::Command::new(&binary)
                .args(["settings", tab])
                .spawn()
                .with_context(|| format!("cannot start {}", binary.display()))
        });
        match child {
            Ok(child) => self.settings = Some(child),
            Err(e) => self.say("I can't open settings", &format!("{e:#}")),
        }
    }

    fn reload(&mut self) -> Result<()> {
        let new = Config::load()?;
        let old = std::mem::replace(&mut self.config, new);
        if self.config.pet != old.pet {
            let (sprites, problem) = load_sprites(&self.config.pet)?;
            self.sprites = sprites;
            self.expression = None;
            self.icon = write_icon(&self.sprites, &self.config.pet);
            if let Some(tray) = &self.tray {
                tray.set_icon(&self.sprites.icon(64));
            }
            self.one_shot = Some((Anim::Waving, 2));
            self.restart_animation();
            if let Some(problem) = problem {
                self.say("That pet didn't work", &problem);
            }
        }
        for source in ["claude", "codex"] {
            if self.config.agent(source).is_some_and(|a| !a.enabled) {
                self.sessions.forget_source(source);
                self.withdraw_messages(|key| key.starts_with(&format!("{source}/")));
            }
        }
        if !self.config.bubbles.enabled {
            self.messages.clear();
        }
        if !self.config.wander.enabled || self.config.wander != old.wander {
            self.walk_to = None;
            self.next_walk = Instant::now() + self.rest();
        }
        if self.config.above_fullscreen != old.above_fullscreen && self.visible {
            // The layer is fixed when a surface is created on older protocols.
            self.place_on_output(self.output.clone());
        } else if self.config.scale != old.scale {
            self.clamp_position();
            self.resize_pet();
        }
        self.sync_tray();
        self.dirty = true;
        Ok(())
    }

    // ---- Agents, reminders and messages ---------------------------------

    fn overall(&self) -> Status {
        self.sessions.overall(|source| self.config.agent(source).is_none_or(|a| a.show_working))
    }

    fn session_changed(&mut self, change: &Change) {
        let key = format!("{}/{}", change.source, change.session);
        // Whatever we said about this session before is out of date.
        self.withdraw_messages(|k| k == key);

        let default = Agent::default();
        let agent = self.config.agent(&change.source).unwrap_or(&default);
        let long_enough =
            change.turn.is_none_or(|t| t.as_secs() >= u64::from(agent.min_turn_seconds));
        let wanted = match change.status {
            Status::Done => agent.announce_done && long_enough,
            Status::Failed => agent.announce_failed,
            Status::NeedsInput => agent.announce_needs_input,
            Status::Working | Status::Idle => false,
        };
        let project = change.project.clone().filter(|_| agent.show_project);
        if !wanted {
            // Quiet results should not leave the pet posing either.
            if matches!(change.status, Status::Done | Status::Failed) {
                self.sessions.dismiss(&change.source, &change.session);
            }
            self.notifier.close(&key);
            self.sync_tray();
            return;
        }

        let name = source_name(&change.source).to_owned();
        let title = match change.status {
            Status::NeedsInput => format!("{name} needs you!"),
            Status::Failed => format!("{name} hit an error"),
            _ => format!("{name} is done!"),
        };
        let body = project.unwrap_or_default();
        // Celebrate good news, and do not keep celebrating through bad news.
        self.one_shot = (change.status == Status::Done).then_some((Anim::Jumping, 2));
        let sticky = change.status == Status::NeedsInput;
        self.push_message(&title, &body, sticky, Some(key.clone()));

        let n = &self.config.integrations.notifications;
        let (enabled, sound) = match change.status {
            Status::NeedsInput => (n.on_needs_input, "dialog-question"),
            Status::Failed => (n.on_failed, "dialog-error"),
            _ => (n.on_done, "complete"),
        };
        if n.enabled && enabled {
            self.notifier.show(Notification {
                key,
                title,
                body,
                icon: self.icon.clone(),
                sticky: sticky && n.sticky_needs_input,
                sound: n.sound.then_some(sound),
            });
        }
        self.sync_tray();
    }

    fn check_reminders(&mut self) {
        if !self.config.reminders.enabled {
            return;
        }
        for reminder in self.reminders.take_due(reminders::now()) {
            let body = if reminder.missed { "This was due while I was away." } else { "" };
            self.one_shot = Some((Anim::Jumping, 3));
            let key = format!("reminder/{}", reminder.text);
            self.push_message(&reminder.text, body, true, Some(key.clone()));
            let n = &self.config.integrations.notifications;
            if n.enabled && n.on_reminder {
                self.notifier.show(Notification {
                    key,
                    title: reminder.text,
                    body: if body.is_empty() { "Reminder".into() } else { body.into() },
                    icon: self.icon.clone(),
                    sticky: true,
                    sound: n.sound.then_some("bell"),
                });
            }
        }
    }

    /// An ordinary bubble that goes away by itself.
    fn say(&mut self, title: &str, body: &str) {
        self.push_message(title, body, false, None);
    }

    fn push_message(&mut self, title: &str, body: &str, sticky: bool, key: Option<String>) {
        if !self.config.bubbles.enabled {
            return;
        }
        let clean = |text: &str| crate::install::clean(text, 300).unwrap_or_default();
        let seconds = Duration::from_secs(self.config.bubbles.seconds.into());
        // Passing remarks replace each other; important ones pile up below.
        self.messages.retain(|m| m.until.is_none());
        self.messages.push(Message {
            title: clean(title),
            body: clean(body),
            until: (!sticky).then(|| Instant::now() + seconds),
            key,
        });
        if self.messages.len() > 20 {
            self.messages.remove(0);
        }
    }

    fn withdraw_messages(&mut self, matches: impl Fn(&str) -> bool) {
        self.messages.retain(|m| !m.key.as_deref().is_some_and(&matches));
    }

    /// Shows, replaces or removes the bubble so that it matches the newest
    /// message.
    fn sync_bubble(&mut self, now: Instant) {
        self.messages.retain(|m| m.until.is_none_or(|t| t > now));
        let wanted =
            if self.menu.is_some() || self.dragging() { None } else { self.messages.last() };
        if self.bubble.as_ref().map(|b| &b.message) == wanted {
            return;
        }
        let wanted = wanted.cloned();
        self.bubble = None;
        if let (Some(message), Some(pet)) = (wanted, &self.pet) {
            let scale = pet.surface.scale;
            let size =
                bubble::measure(&message, scale as f32, self.text.get_or_insert_with(Text::new));
            let (layer, surface) = self.layer_surface("petd-bubble", size, scale);
            self.bubble = Some(Bubble { layer, surface, message, tail: (0.0, true) });
            self.move_bubble();
            if let Some(bubble) = &self.bubble {
                bubble.layer.commit();
            }
        }
    }

    fn sync_tray(&mut self) {
        if !self.config.tray.enabled {
            self.tray = None;
            return;
        }
        let overall = self.overall();
        let state = tray::State {
            pet: self.sprites.name.clone(),
            status: match overall {
                Status::Idle => "Relaxing",
                Status::Working => "An agent is working",
                Status::Done => "An agent is done",
                Status::Failed => "An agent hit an error",
                Status::NeedsInput => "An agent needs you",
            }
            .into(),
            needs_attention: overall == Status::NeedsInput,
            visible: self.visible,
            wander: self.config.wander.enabled,
            installer: self.config.installer.enabled,
        };
        match &mut self.tray {
            Some(tray) => tray.update(state),
            None => {
                let sender = self.sender.clone();
                let send = move |action| {
                    let _ = sender.send(Input::Menu(action));
                };
                match Tray::start(state, &self.sprites.icon(64), send) {
                    Ok(tray) => self.tray = Some(tray),
                    Err(e) => eprintln!("petd: no tray icon: {e:#}"),
                }
            }
        }
    }

    // ---- Placement ------------------------------------------------------

    fn sprite_size(&self) -> (u32, u32) {
        let scaled = |native: u32| ((native as f32 * self.config.scale).round() as u32).max(16);
        (scaled(CELL_W), scaled(CELL_H))
    }

    fn surface_size(&self) -> (u32, u32) {
        let (w, h) = self.sprite_size();
        (w + 2 * MARGIN, h + HEADROOM)
    }

    fn preferred_output(&self) -> Option<WlOutput> {
        let name = self.saved.output.as_ref()?;
        self.outputs.outputs().find(|o| self.output_name(o).as_ref() == Some(name))
    }

    fn output_name(&self, output: &WlOutput) -> Option<String> {
        self.outputs.info(output)?.name
    }

    /// Position and size of the current screen among all screens.
    fn output_rect(&self, output: &WlOutput) -> Option<(f64, f64, f64, f64)> {
        let info = self.outputs.info(output)?;
        let ((x, y), (w, h)) = (info.logical_position?, info.logical_size?);
        Some((x.into(), y.into(), w.into(), h.into()))
    }

    fn take_down(&mut self) {
        self.menu = None;
        self.bubble = None;
        self.pet = None;
        self.probe = None;
        self.press = None;
        self.walk_to = None;
    }

    /// (Re)creates the pet on a screen, or wherever the compositor likes. The
    /// pet itself appears once the free area is known.
    fn place_on_output(&mut self, output: Option<WlOutput>) {
        self.take_down();
        self.free_area = None;
        self.output = output;
        if !self.visible || self.outputs.outputs().next().is_none() {
            return;
        }
        let probe = self.layer_shell.create_layer_surface(
            &self.qh,
            self.compositor.create_surface(&self.qh),
            Layer::Background,
            Some("petd-probe"),
            self.output.as_ref(),
        );
        probe.set_anchor(Anchor::all());
        probe.set_keyboard_interactivity(KeyboardInteractivity::None);
        probe.commit();
        self.probe = Some(probe);
    }

    fn free_area_changed(&mut self, area: (u32, u32)) {
        if area.0 == 0 || area.1 == 0 {
            return;
        }
        self.free_area = Some(area);
        if self.pet.is_some() {
            self.clamp_position();
            self.move_pet();
            return;
        }
        let (width, _) = self.sprite_size();
        let start = (f64::from(area.0) - f64::from(width) - NOTIFICATION_ROOM, 0.0);
        self.position = self.saved.position.unwrap_or(start);
        self.clamp_position();
        self.last_step = Instant::now();

        let (layer, surface) = self.layer_surface("petd", self.surface_size(), 1.0);
        self.pet = Some(PetSurface { layer, surface, region_for: None, margins: None });
        self.move_pet();
        self.dirty = true;
    }

    fn layer_surface(
        &self,
        namespace: &str,
        size: (u32, u32),
        scale: f64,
    ) -> (LayerSurface, Surface) {
        let layer = if self.config.above_fullscreen { Layer::Overlay } else { Layer::Top };
        let wl = self.compositor.create_surface(&self.qh);
        let surface = Surface::new(wl.clone(), size, scale, &self.scaling, &self.qh);
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            wl,
            layer,
            Some(namespace.to_owned()),
            self.output.as_ref(),
        );
        layer.set_anchor(Anchor::BOTTOM | Anchor::LEFT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_size(size.0, size.1);
        (layer, surface)
    }

    fn clamp_position(&mut self) {
        let Some((aw, ah)) = self.free_area else { return };
        let (w, h) = self.sprite_size();
        self.position.0 = self.position.0.clamp(0.0, (f64::from(aw) - f64::from(w)).max(0.0));
        self.position.1 = self.position.1.clamp(0.0, (f64::from(ah) - f64::from(h)).max(0.0));
    }

    fn move_pet(&mut self) {
        let (x, y) = self.position;
        let margins = (x.round() as i32 - MARGIN as i32, y.round() as i32);
        let Some(pet) = &mut self.pet else { return };
        if pet.margins != Some(margins) {
            pet.margins = Some(margins);
            pet.layer.set_margin(0, 0, margins.1, margins.0);
            pet.layer.commit();
            self.move_bubble();
            if let Some(bubble) = &self.bubble {
                bubble.layer.commit();
            }
        }
    }

    fn resize_pet(&mut self) {
        let size = self.surface_size();
        if let Some(pet) = &mut self.pet {
            pet.surface.size = size;
            pet.region_for = None;
            pet.layer.set_size(size.0, size.1);
            pet.margins = None;
        }
        self.bubble = None;
        self.move_pet();
        self.dirty = true;
    }

    /// Puts the bubble above the pet, or below it when there is no room.
    fn move_bubble(&mut self) {
        // The waiting pose may have something floating above its head.
        let waiting = self.overall() == Status::NeedsInput;
        let pose = if waiting { Anim::Waiting } else { Anim::Idle };
        let (Some(bubble), Some((aw, ah))) = (&mut self.bubble, self.free_area) else { return };
        let (w, h) = bubble.surface.size;
        let (sprite_w, sprite_h) = (
            f64::from((CELL_W as f32 * self.config.scale).round()),
            f64::from((CELL_H as f32 * self.config.scale).round()),
        );
        let centre = self.position.0 + sprite_w / 2.0;
        let left = (centre - f64::from(w) / 2.0).clamp(0.0, f64::from(aw.saturating_sub(w)));
        let head = self.position.1 + sprite_h * (1.0 - f64::from(self.sprites.top(pose)));
        let above = head + 2.0;
        let down = above + f64::from(h) <= f64::from(ah);
        let bottom = if down { above } else { (self.position.1 - f64::from(h)).max(0.0) };
        // Keep the tail on the straight part of the outline.
        let inset = 28.0_f64.min(f64::from(w) / 2.0);
        let tail = ((centre - left).clamp(inset, f64::from(w) - inset) as f32, down);
        bubble.layer.set_margin(0, 0, bottom.round() as i32, left.round() as i32);
        if bubble.tail != tail {
            bubble.tail = tail;
            if bubble.surface.configured {
                let map = bubble.draw(self.text.get_or_insert_with(Text::new));
                bubble.surface.present(&mut self.pool, &map);
            }
        }
    }

    fn remember_position(&mut self) {
        if self.free_area.is_none() {
            return;
        }
        let new = Saved {
            position: Some(self.position),
            output: self.output.as_ref().and_then(|o| self.output_name(o)),
        };
        if new != self.saved {
            self.saved = new;
            self.saved.save();
        }
    }

    fn scale_changed(&mut self, wl: &WlSurface, scale: f64) {
        if scale <= 0.0 {
            return;
        }
        if let Some(pet) = &mut self.pet
            && pet.surface.wl() == wl
        {
            pet.surface.scale = scale;
            self.dirty = true;
        } else if let Some(bubble) = &mut self.bubble
            && bubble.surface.wl() == wl
        {
            bubble.surface.scale = scale;
            self.draw_bubble();
        } else if let Some(menu) = &mut self.menu
            && menu.surface.wl() == wl
        {
            menu.surface.scale = scale;
            self.draw_menu();
        }
    }

    // ---- Interaction ----------------------------------------------------

    fn dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.dragging)
    }

    fn press_pet(&mut self, serial: u32, at: (f64, f64)) {
        self.menu = None;
        self.walk_to = None;
        let grab = (at.0 - f64::from(MARGIN), at.1 - f64::from(HEADROOM));
        let cursor = self.global_position(grab);
        self.press = Some(Press { serial, moved: (0.0, 0.0), dragging: false, grab, cursor });
    }

    /// Converts a point on the sprite to coordinates spanning all screens.
    fn global_position(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (ox, oy, _, oh) =
            self.output.as_ref().and_then(|o| self.output_rect(o)).unwrap_or_default();
        let height = f64::from(self.sprite_size().1);
        (ox + self.position.0 + x, oy + oh - self.position.1 - height + y)
    }

    fn drag(&mut self, delta: (f64, f64)) {
        if self.press.is_none() {
            return;
        }
        let screens: Vec<_> = self.outputs.outputs().filter_map(|o| self.output_rect(&o)).collect();
        let Some(press) = &mut self.press else { return };
        press.moved.0 += delta.0;
        press.moved.1 += delta.1;
        if !press.dragging {
            if press.moved.0.hypot(press.moved.1) < 5.0 {
                return;
            }
            press.dragging = true;
        }
        // The pointer stops at the edge of the screens but keeps reporting
        // motion, so stop there too or the pet would slip away from it.
        let target = (press.cursor.0 + delta.0, press.cursor.1 + delta.1);
        let cursor = nearest_point(&screens, target);
        let step = (cursor.0 - press.cursor.0, cursor.1 - press.cursor.1);
        press.cursor = cursor;
        self.position.0 += step.0;
        self.position.1 -= step.1;
        if step.0.abs() > 0.4 {
            self.facing_right = step.0 > 0.0;
        }
        self.move_pet();
    }

    fn release_pet(&mut self) {
        let Some(press) = self.press.take() else { return };
        if !press.dragging {
            return self.click(press.serial);
        }
        // Dropped on another screen?
        let target = self.outputs.outputs().find(|o| {
            self.output_rect(o).is_some_and(|(x, y, w, h)| {
                let (cx, cy) = press.cursor;
                cx >= x && cx < x + w && cy >= y && cy < y + h
            })
        });
        let moved = target.is_some() && self.output.is_some() && target != self.output;
        if let (true, Some(output)) = (moved, target)
            && let Some((x, y, _, h)) = self.output_rect(&output)
        {
            let height = f64::from(self.sprite_size().1);
            let left = press.cursor.0 - press.grab.0 - x;
            let bottom = (y + h) - (press.cursor.1 - press.grab.1) - height;
            self.saved =
                Saved { position: Some((left, bottom)), output: self.output_name(&output) };
            self.saved.save();
            return self.place_on_output(Some(output));
        }
        self.clamp_position();
        self.move_pet();
        self.remember_position();
        self.next_walk = Instant::now() + self.rest();
    }

    fn click(&mut self, serial: u32) {
        let now = Instant::now();
        let summaries = self.sessions.summaries();
        if self.config.click_reactions {
            self.one_shot = Some((if self.chance(3) { Anim::Waving } else { Anim::Jumping }, 1));
            if !self.config.reduced_motion {
                for i in 0..5 {
                    let heart = Heart {
                        x: 0.5 + (self.roll() - 0.5) * 0.6,
                        drift: (self.roll() - 0.5) * 26.0,
                        size: 5.0 + self.roll() * 4.0,
                        born: now + Duration::from_millis(i * 90),
                    };
                    self.hearts.push(heart);
                }
            }
        }
        // Clicking means "I saw it".
        for summary in &summaries {
            if summary.status > Status::Working {
                self.withdraw_messages(|key| key.starts_with(&format!("{}/", summary.source)));
            }
        }
        self.sessions.acknowledge();
        self.sync_tray();
        self.open_menu(serial, summaries, false);
    }

    fn open_menu(
        &mut self,
        serial: u32,
        sessions: Vec<crate::sessions::Summary>,
        right_click: bool,
    ) {
        const GREETINGS: [&str; 8] = [
            "*happy wiggle*",
            "Hi! I missed you.",
            "Boop!",
            "*purrs*",
            "You're doing great.",
            "Need anything?",
            "That tickles!",
            "Best human ever.",
        ];
        let greeting = GREETINGS[(self.roll() * GREETINGS.len() as f32) as usize % GREETINGS.len()];
        let layout = menu::Layout::new(menu::Content {
            pet: self.sprites.name.clone(),
            greeting: if self.config.click_reactions { greeting } else { "What can I do?" }.into(),
            sessions,
            installer: self.config.installer.enabled,
            reminders: self.config.reminders.enabled,
            wander: self.config.wander.enabled,
            emotions: right_click.then(|| {
                Emotion::ALL
                    .into_iter()
                    .filter(|&emotion| self.sprites.emotion_animation(emotion).is_some())
                    .collect()
            }),
        });
        if let Err(e) = self.show_menu(serial, layout) {
            eprintln!("petd: cannot open the menu: {e:#}");
        }
    }

    fn show_menu(&mut self, serial: u32, layout: menu::Layout) -> Result<()> {
        let (sprite_w, sprite_h) = self.sprite_size();
        let Some(pet) = &self.pet else { return Ok(()) };
        let positioner = XdgPositioner::new(&self.xdg_shell)?;
        positioner.set_size(layout.size.0 as i32, layout.size.1 as i32);
        positioner.set_anchor_rect(
            MARGIN as i32,
            HEADROOM as i32,
            sprite_w as i32,
            sprite_h as i32,
        );
        // Open towards the middle of the screen, beside the pet, so that the
        // menu does not cover its reaction.
        let centre = self.position.0 + f64::from(sprite_w) / 2.0;
        let on_left = self.free_area.is_some_and(|(w, _)| centre > f64::from(w) / 2.0);
        let (anchor, gravity) = if on_left {
            (xdg_positioner::Anchor::BottomLeft, xdg_positioner::Gravity::TopLeft)
        } else {
            (xdg_positioner::Anchor::BottomRight, xdg_positioner::Gravity::TopRight)
        };
        positioner.set_anchor(anchor);
        positioner.set_gravity(gravity);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY,
        );
        let wl = self.compositor.create_surface(&self.qh);
        let surface =
            Surface::new(wl.clone(), layout.size, pet.surface.scale, &self.scaling, &self.qh);
        let popup = Popup::from_surface(None, &positioner, &self.qh, wl, &self.xdg_shell)?;
        pet.layer.get_popup(popup.xdg_popup());
        // The grab closes the menu when the user clicks anywhere else.
        if let Some(pointer) = self.pointers.first() {
            popup.xdg_popup().grab(&pointer.seat, serial);
        }
        popup.wl_surface().commit();
        self.menu = Some(Menu::new(popup, surface, layout));
        Ok(())
    }

    fn click_bubble(&mut self) {
        if let Some(message) = self.messages.pop() {
            if let Some(key) = &message.key {
                if let Some((source, session)) = key.split_once('/') {
                    self.sessions.dismiss(source, session);
                }
                self.notifier.close(key);
            }
            self.sync_tray();
        }
    }

    // ---- Time -----------------------------------------------------------

    /// Does everything that is due and returns when to wake up next.
    fn advance(&mut self, now: Instant) -> Instant {
        if self.sessions.expire(now) {
            self.sync_tray();
        }
        if now >= self.next_clock {
            self.check_reminders();
            // Wake up on time for a reminder that is only seconds away.
            let wait = self.reminders.next_due().map_or(CLOCK_TICK, |due| {
                Duration::from_secs(
                    (due - reminders::now()).clamp(1, CLOCK_TICK.as_secs() as i64) as u64
                )
            });
            self.next_clock = now + wait;
        }
        if let Some(child) = &mut self.settings
            && !matches!(child.try_wait(), Ok(None))
        {
            self.settings = None;
        }
        self.sync_bubble(now);

        let mut wake = self.next_clock;
        if let Some(expression) = &self.expression {
            if now >= expression.until
                || (expression.source == EmotionSource::Browser && !self.can_show_browser_emotion())
            {
                self.expression = None;
            } else {
                wake = wake.min(expression.until);
            }
        }
        if let Some(until) = self.messages.iter().filter_map(|m| m.until).min() {
            wake = wake.min(until);
        }
        if self.pet.is_none() {
            return wake;
        }
        if let Some(next) = self.walk(now) {
            wake = wake.min(next);
        }
        if let Some(next) = self.animate(now) {
            wake = wake.min(next);
        }
        if !self.hearts.is_empty() {
            self.hearts
                .retain(|h| now.saturating_duration_since(h.born).as_secs_f32() < HEART_LIFE);
            self.dirty = true;
            wake = wake.min(now + HEART_TICK);
        }
        if self.dirty {
            self.draw_pet(now);
        }
        wake
    }

    fn rest(&mut self) -> Duration {
        let average = self.config.wander.rest_seconds as f32;
        Duration::from_secs_f32(average * (0.5 + self.roll()))
    }

    fn walk(&mut self, now: Instant) -> Option<Instant> {
        let elapsed = now.saturating_duration_since(self.last_step).as_secs_f64().min(0.1);
        self.last_step = now;
        let calm = self.config.wander.enabled
            && !self.config.reduced_motion
            && self.press.is_none()
            && self.menu.is_none()
            && self.expression.is_none()
            && self.messages.is_empty()
            && self.overall() == Status::Idle;
        if !calm {
            self.walk_to = None;
            self.next_walk = self.next_walk.max(now + Duration::from_secs(5));
            return None;
        }
        let Some(target) = self.walk_to else {
            if now < self.next_walk {
                return Some(self.next_walk);
            }
            let (width, _) = self.sprite_size();
            let limit = (f64::from(self.free_area?.0) - f64::from(width)).max(0.0);
            let distance = 80.0 + f64::from(self.roll()) * 320.0;
            let right = if self.position.0 < distance {
                true
            } else if self.position.0 > limit - distance {
                false
            } else {
                self.chance(2)
            };
            let target = self.position.0 + if right { distance } else { -distance };
            self.walk_to = Some(target.clamp(0.0, limit));
            self.facing_right = right;
            return Some(now);
        };
        if self.one_shot.is_none() {
            let step = f64::from(self.config.wander.speed) * elapsed;
            let left = target - self.position.0;
            if left.abs() <= step {
                self.position.0 = target;
                self.walk_to = None;
                self.next_walk = now + self.rest();
                self.remember_position();
            } else {
                self.position.0 += step * left.signum();
            }
            self.move_pet();
        }
        Some(now + WALK_TICK)
    }

    /// What the pet should be doing right now.
    fn desired(&self) -> Anim {
        let walking = if self.facing_right { Anim::RunningRight } else { Anim::RunningLeft };
        if self.dragging() {
            return walking;
        }
        if let Some((anim, _)) = self.one_shot {
            return anim;
        }
        if let Some(expression) = &self.expression {
            return expression.anim;
        }
        match self.overall() {
            Status::NeedsInput => Anim::Waiting,
            Status::Failed => Anim::Failed,
            Status::Done => Anim::Review,
            Status::Working => Anim::Running,
            Status::Idle if self.walk_to.is_some() => walking,
            Status::Idle => Anim::Idle,
        }
    }

    fn can_show_browser_emotion(&self) -> bool {
        self.visible
            && self.pet.is_some()
            && self.menu.is_none()
            && self.press.is_none()
            && self.messages.is_empty()
            && self.one_shot.is_none()
            && self.overall() == Status::Idle
    }

    fn express(&mut self, emotion: Emotion, source: EmotionSource, now: Instant) -> bool {
        let Some(anim) = self.sprites.emotion_animation(emotion) else { return false };
        if source == EmotionSource::Browser {
            if now < self.next_browser_emotion
                || self.expression.is_some()
                || !self.can_show_browser_emotion()
            {
                return false;
            }
            self.next_browser_emotion = now + BROWSER_EMOTION_COOLDOWN;
        } else {
            self.one_shot = None;
        }
        self.expression = Some(Expression { emotion, anim, source, until: now + EMOTION_DURATION });
        self.restart_animation();
        true
    }

    fn restart_animation(&mut self) {
        self.player.frame = usize::MAX;
        self.player.next = Instant::now();
        if let Some(pet) = &mut self.pet {
            pet.region_for = None;
        }
        self.dirty = true;
    }

    fn animate(&mut self, now: Instant) -> Option<Instant> {
        if self.config.reduced_motion {
            self.one_shot = None;
        }
        let desired = self.desired();
        if desired != self.player.anim || self.player.frame == usize::MAX {
            self.player =
                Player { anim: desired, frame: 0, next: now + self.frame_time(desired, 0) };
            self.dirty = true;
        } else if self.config.reduced_motion {
            return None;
        } else if now >= self.player.next {
            let next = self.player.frame + 1;
            if next < self.sprites.frame_count(desired) {
                self.player.frame = next;
                self.player.next = now + self.frame_time(desired, next);
            } else {
                self.player.frame = 0;
                let mut pause = self.frame_time(desired, 0);
                let length: u32 = (0..self.sprites.frame_count(desired))
                    .map(|i| self.sprites.duration_ms(desired, i))
                    .sum();
                if let Some((_, loops)) = &mut self.one_shot {
                    // Some pets have clips of several seconds; once is enough.
                    *loops = if length > 2000 { 0 } else { loops.saturating_sub(1) };
                    if *loops == 0 {
                        self.one_shot = None;
                        return Some(now);
                    }
                } else if desired == Anim::Idle {
                    // Sit still for a while between breaths. It looks calmer,
                    // and costs no CPU time.
                    pause += Duration::from_secs_f32(1.0 + 3.0 * self.roll());
                }
                self.player.next = now + pause;
            }
            self.dirty = true;
        }
        (!self.config.reduced_motion).then_some(self.player.next)
    }

    fn frame_time(&self, anim: Anim, frame: usize) -> Duration {
        Duration::from_millis(self.sprites.duration_ms(anim, frame).into())
    }

    // ---- Drawing --------------------------------------------------------

    fn draw_pet(&mut self, now: Instant) {
        let (width, height) = self.sprite_size();
        let anim = self.sprites.resolve(self.player.anim);
        let Some(pet) = &mut self.pet else { return };
        if !pet.surface.configured {
            return;
        }
        let scale = pet.surface.scale as f32;
        let mut map = pet.surface.blank();
        let pixels = |logical: u32| ((logical as f32 * scale).round() as u32).max(1);
        let frame = self.player.frame.min(self.sprites.frame_count(anim) - 1);
        let sprite = self.sprites.frame(anim, frame, pixels(width), pixels(height));
        map.draw_pixmap(
            pixels(MARGIN) as i32,
            pixels(HEADROOM) as i32,
            sprite.as_ref(),
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
        let head = HEADROOM as f32 + height as f32 * self.sprites.top(Anim::Idle);
        for heart in &self.hearts {
            let Some(age) = now.checked_duration_since(heart.born) else { continue };
            let t = age.as_secs_f32() / HEART_LIFE;
            let x = MARGIN as f32 + width as f32 * heart.x + heart.drift * t;
            let y = head + 8.0 - t * (head + 2.0).min(70.0);
            let size = heart.size * (0.4 + 0.6 * (t * 5.0).min(1.0)) * scale;
            let path = draw::heart(x * scale, y * scale, size);
            draw::stroke(&mut map, &path, draw::PAPER, 2.5 * scale * (1.0 - t));
            draw::fill(&mut map, &path, draw::HEART, 1.0 - t * t);
        }

        if pet.region_for != Some(anim)
            && let Ok(region) = Region::new(&self.compositor)
        {
            for (x, y, w, h) in self.sprites.mask(anim) {
                region.add(
                    (MARGIN as f32 + x * width as f32).floor() as i32,
                    (HEADROOM as f32 + y * height as f32).floor() as i32,
                    (w * width as f32).ceil() as i32 + 1,
                    (h * height as f32).ceil() as i32 + 1,
                );
            }
            pet.surface.wl().set_input_region(Some(region.wl_region()));
            pet.region_for = Some(anim);
        }
        self.dirty = !pet.surface.present(&mut self.pool, &map) && self.hearts.is_empty();
    }

    fn draw_bubble(&mut self) {
        if let Some(bubble) = &mut self.bubble
            && bubble.surface.configured
        {
            let map = bubble.draw(self.text.get_or_insert_with(Text::new));
            bubble.surface.present(&mut self.pool, &map);
        }
    }

    fn draw_menu(&mut self) {
        if let Some(menu) = &mut self.menu
            && menu.surface.configured
        {
            let map = menu.draw(self.text.get_or_insert_with(Text::new));
            menu.surface.present(&mut self.pool, &map);
        }
    }

    // ---- Chance ---------------------------------------------------------

    /// A number from 0 up to 1. Good enough for a pet.
    fn roll(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 40) as f32 / (1u64 << 24) as f32
    }

    fn chance(&mut self, one_in: u32) -> bool {
        self.roll() * (one_in as f32) < 1.0
    }
}

/// The point inside any of the rectangles that is closest to `p`.
fn nearest_point(rects: &[(f64, f64, f64, f64)], p: (f64, f64)) -> (f64, f64) {
    rects
        .iter()
        .map(|&(x, y, w, h)| (p.0.clamp(x, x + w - 1.0), p.1.clamp(y, y + h - 1.0)))
        .min_by(|a, b| {
            let distance = |q: &(f64, f64)| (q.0 - p.0).hypot(q.1 - p.1);
            distance(a).total_cmp(&distance(b))
        })
        .unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::nearest_point;

    #[test]
    fn dragging_stops_at_the_edge_of_the_screens() {
        let screens = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1280.0, 720.0)];
        assert_eq!(nearest_point(&screens, (100.0, 100.0)), (100.0, 100.0));
        assert_eq!(nearest_point(&screens, (2500.0, 50.0)), (2500.0, 50.0));
        assert_eq!(nearest_point(&screens, (-50.0, 2000.0)), (0.0, 1079.0));
        assert_eq!(nearest_point(&[], (3.0, 4.0)), (3.0, 4.0));
    }
}
