//! The `petd` command: starts the pet and talks to it.

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use petd::{
    anim::Anim,
    config::Config,
    install,
    integrations::{self, AgentId, HookStatus},
    ipc::{self, Request},
    paths, pets,
    reminders::{self, Reminder, Repeat},
    sessions::{AgentEvent, EventKind},
    settings,
    sources::{self, SourceId},
};

/// A desktop pet that keeps an eye on your coding agents.
///
/// Run without a command to start the pet.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Bring the pet back after hiding it
    Show,
    /// Hide the pet without stopping it
    Hide,
    /// Stop petd
    Quit,
    /// Print what the pet is doing, as JSON
    Status,
    /// Open the settings window
    Settings {
        #[arg(default_value = "general")]
        tab: settings::Tab,
    },
    /// Make the pet say something
    Say { text: String },
    /// Play an animation, such as waving or jumping
    React { animation: Anim },
    /// Register the installed native host for a specific browser extension ID
    BrowserHost { browser: Browser, extension_id: String },
    /// Set a reminder: petd remind 10m "Tea is ready"
    Remind {
        /// "10m", "1h30m", "15:30" or "9am"
        when: String,
        text: String,
        /// Repeat after this long, for example "45m"
        #[arg(long, conflicts_with = "daily")]
        every: Option<String>,
        /// Repeat at the same time every day
        #[arg(long)]
        daily: bool,
    },
    /// List reminders, or remove one
    Reminders {
        #[arg(long, value_name = "ID")]
        remove: Option<u64>,
    },
    /// Run a command and let the pet tell you when it finishes
    Run {
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<String>,
    },
    /// Choose, find and install pets
    #[command(subcommand)]
    Pets(PetsCommand),
    /// Turn integrations on and off
    #[command(subcommand)]
    Integrations(IntegrationsCommand),
    /// Called by Claude Code and Codex
    #[command(hide = true)]
    Hook { agent: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Browser {
    Chromium,
    Chrome,
}

#[derive(Subcommand)]
enum PetsCommand {
    /// List installed pets
    List,
    /// Switch to an installed pet
    Use { id: String },
    /// Search a gallery: petdex, codex-pets, openpets, pokepets or local
    Search {
        source: String,
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        page: usize,
    },
    /// Install a pet from a gallery
    Install { source: String, id: String },
    /// Import a pet folder in the Codex format
    Import { folder: PathBuf },
    /// Remove an installed pet
    Remove { id: String },
}

#[derive(Subcommand)]
enum IntegrationsCommand {
    /// Show every integration and whether it is set up
    Status,
    /// Turn on claude, codex or notifications
    Enable { name: String },
    /// Turn off claude, codex or notifications
    Disable { name: String },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("petd: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let request = match cli.command {
        None if ipc::is_running() => Request::Show,
        None => {
            petd::daemon::run()?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Hook { agent }) => {
            // An unknown agent comes from a newer or older config; stay quiet.
            if let Some(agent) = AgentId::from_key(&agent) {
                integrations::run_hook(agent);
            }
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Run { command }) => return run_command(&command),
        Some(Command::Settings { tab }) => {
            settings::run(tab)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Pets(command)) => {
            run_pets(command)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Integrations(command)) => {
            run_integrations(command)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Status) => {
            println!("{:#}", ipc::call(&Request::Status)?);
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Remind { when, text, every, daily }) => {
            let repeat = match every {
                Some(every) => Some(Repeat::Every(reminders::parse_duration(&every)?)),
                None => daily.then_some(Repeat::Daily),
            };
            let due = reminders::parse_when(&when)?;
            ipc::call(&Request::Remind { text, due, repeat })?;
            println!("I'll remind you {}.", reminders::describe(due));
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Reminders { remove: None }) => {
            let list: Vec<Reminder> = serde_json::from_value(ipc::call(&Request::Reminders)?)?;
            for r in &list {
                println!("{:>4}  {}  {}", r.id, reminders::describe(r.due), r.text);
            }
            if list.is_empty() {
                println!("No reminders.");
            }
            return Ok(ExitCode::SUCCESS);
        }
        Some(Command::Reminders { remove: Some(id) }) => Request::RemoveReminder { id },
        Some(Command::Show) => Request::Show,
        Some(Command::Hide) => Request::Hide,
        Some(Command::Quit) => Request::Quit,
        Some(Command::Say { text }) => Request::Say { text },
        Some(Command::React { animation }) => Request::React { anim: animation },
        Some(Command::BrowserHost { browser, extension_id }) => {
            register_browser_host(browser, &extension_id)?;
            return Ok(ExitCode::SUCCESS);
        }
    };
    ipc::call(&request)?;
    Ok(ExitCode::SUCCESS)
}

fn register_browser_host(browser: Browser, extension_id: &str) -> Result<()> {
    ensure!(
        extension_id.len() == 32 && extension_id.bytes().all(|b| (b'a'..=b'p').contains(&b)),
        "expected the 32-letter extension ID from the browser's extensions page"
    );
    let host = paths::own_binary()?.with_file_name("petd-browser-host");
    let host = host.canonicalize().context("install petd-browser-host alongside petd first")?;
    ensure!(host.is_file(), "petd-browser-host must be an executable file");
    let host = host.to_str().context("the native host path must be valid UTF-8")?;
    let config_dir = match browser {
        Browser::Chromium => "chromium",
        Browser::Chrome => "google-chrome",
    };
    let path =
        paths::config_home().join(config_dir).join("NativeMessagingHosts/dev.petd.emotions.json");
    let manifest = serde_json::json!({
        "name": "dev.petd.emotions",
        "description": "petd emotion requests",
        "path": host,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{extension_id}/")],
    });
    paths::write_atomic(&path, &serde_json::to_vec_pretty(&manifest)?)?;
    println!("Registered petd native host at {}", path.display());
    Ok(())
}

/// Tells a running pet to pick up changed files.
fn reload() -> Result<()> {
    if ipc::is_running() { ipc::call(&Request::Reload).map(drop) } else { Ok(()) }
}

fn run_command(command: &[String]) -> Result<ExitCode> {
    let event = |kind| {
        let name = std::path::Path::new(&command[0]).file_name().unwrap_or_default();
        let event = AgentEvent {
            source: "command".into(),
            session: std::process::id().to_string(),
            kind,
            project: Some(name.to_string_lossy().into_owned()),
        };
        // The command matters more than the pet.
        let _ = ipc::post(&Request::Event { event });
    };
    event(EventKind::TurnStarted);
    let status = std::process::Command::new(&command[0]).args(&command[1..]).status();
    event(if status.as_ref().is_ok_and(|s| s.success()) {
        EventKind::Done
    } else {
        EventKind::Failed
    });
    let status = status.with_context(|| format!("cannot run {}", command[0]))?;
    Ok(ExitCode::from(status.code().map_or(1, |code| code as u8)))
}

fn run_pets(command: PetsCommand) -> Result<()> {
    let mut config = Config::load()?;
    match command {
        PetsCommand::List => {
            for pet in pets::list() {
                let mark = if pet.id == config.pet { "*" } else { " " };
                println!("{mark} {:<40} {} ({})", pet.id, pet.name, pet.source);
            }
        }
        PetsCommand::Use { id } => {
            config.pet = pets::manifest(&id)?.id;
            config.save()?;
            reload()?;
        }
        PetsCommand::Search { source, query, page } => {
            let source = source_from(&config, &source)?;
            let found = source.search(&query, page.max(1) - 1)?;
            for pet in &found.pets {
                println!("{:<36} {}", pet.id, pet.name);
            }
            println!("{} pets in total, page {}.", found.total, page.max(1));
        }
        PetsCommand::Install { source, id } => {
            let source = source_from(&config, &source)?;
            let pet = sources::find(source, &id)?.install()?;
            println!("Installed {}. Switch to it with: petd pets use {}", pet.name, pet.id);
        }
        PetsCommand::Import { folder } => {
            ensure!(config.installer.enabled, "the pet installer is turned off in settings");
            let pet = install::local_folder(&folder)?;
            println!("Imported {}. Switch to it with: petd pets use {}", pet.name, pet.id);
        }
        PetsCommand::Remove { id } => {
            pets::remove(&id)?;
            if config.pet == id {
                config.pet = pets::BUILTIN_ID.into();
                config.save()?;
                reload()?;
            }
        }
    }
    Ok(())
}

fn source_from(config: &Config, key: &str) -> Result<SourceId> {
    ensure!(config.installer.enabled, "the pet installer is turned off in settings");
    let source = SourceId::from_key(key).with_context(|| {
        format!(
            "unknown gallery {key:?}; use one of: {}",
            SourceId::ALL.map(SourceId::key).join(", ")
        )
    })?;
    ensure!(
        config.installer.sources.contains(&source),
        "{} is turned off in settings",
        source.name()
    );
    Ok(source)
}

fn run_integrations(command: IntegrationsCommand) -> Result<()> {
    let mut config = Config::load()?;
    let (name, enable) = match command {
        IntegrationsCommand::Status => {
            for agent in AgentId::ALL {
                let enabled = config.agent(agent.key()).is_some_and(|a| a.enabled);
                let state = match (enabled, agent.status()) {
                    (true, HookStatus::Installed) => "on".into(),
                    (false, HookStatus::Missing) => "off".into(),
                    (_, HookStatus::Unreadable(e)) => format!("problem: {e}"),
                    (true, _) => {
                        format!("needs repair; run: petd integrations enable {}", agent.key())
                    }
                    (false, _) => format!(
                        "off, but hooks remain; run: petd integrations disable {}",
                        agent.key()
                    ),
                };
                println!("{:<14} {state}", agent.key());
                if let Some(note) = agent.note().filter(|_| enabled) {
                    println!("{:<14} note: {note}", "");
                }
            }
            let on = config.integrations.notifications.enabled;
            println!("{:<14} {}", "notifications", if on { "on" } else { "off" });
            return Ok(());
        }
        IntegrationsCommand::Enable { name } => (name, true),
        IntegrationsCommand::Disable { name } => (name, false),
    };
    if name == "notifications" {
        config.integrations.notifications.enabled = enable;
    } else if let Some(agent) = AgentId::from_key(&name) {
        agent.set_enabled(&mut config, enable)?;
        println!("Updated {}.", agent.hooks_file().display());
        if let Some(note) = agent.note().filter(|_| enable) {
            println!("{note}");
        }
    } else {
        bail!("unknown integration {name:?}; use claude, codex or notifications");
    }
    config.save()?;
    reload()
}
