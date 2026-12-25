//! User settings, stored in `~/.config/petd/config.toml`.

use std::fs;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{paths, pets, sources::SourceId};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Id of the active pet.
    pub pet: String,
    /// Sprite size relative to the native 192x208 frame.
    pub scale: f32,
    /// Show still poses instead of animating.
    pub reduced_motion: bool,
    /// Stay visible on top of fullscreen windows.
    pub above_fullscreen: bool,
    /// Hearts, jumps and greetings when the pet is clicked.
    pub click_reactions: bool,
    /// Colours of the settings window.
    pub theme: Theme,
    pub bubbles: Bubbles,
    pub wander: Wander,
    pub tray: Toggle,
    pub reminders: Toggle,
    pub installer: Installer,
    pub integrations: Integrations,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pet: pets::BUILTIN_ID.into(),
            scale: 0.6,
            reduced_motion: false,
            above_fullscreen: false,
            click_reactions: true,
            theme: Theme::default(),
            bubbles: Bubbles::default(),
            wander: Wander::default(),
            tray: Toggle::default(),
            reminders: Toggle::default(),
            installer: Installer::default(),
            integrations: Integrations::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// Whatever the desktop uses.
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toggle {
    pub enabled: bool,
}

impl Default for Toggle {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bubbles {
    pub enabled: bool,
    /// How long ordinary bubbles stay up. "Needs you" bubbles and reminders
    /// stay until they are dealt with.
    pub seconds: u32,
}

impl Default for Bubbles {
    fn default() -> Self {
        Self { enabled: true, seconds: 8 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wander {
    pub enabled: bool,
    /// Walking speed in logical pixels per second.
    pub speed: u32,
    /// Average rest between walks.
    pub rest_seconds: u32,
}

impl Default for Wander {
    fn default() -> Self {
        Self { enabled: true, speed: 45, rest_seconds: 40 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Installer {
    pub enabled: bool,
    pub sources: Vec<SourceId>,
}

impl Default for Installer {
    fn default() -> Self {
        Self { enabled: true, sources: SourceId::ALL.to_vec() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Integrations {
    pub claude: Agent,
    pub codex: Agent,
    pub notifications: Notifications,
}

/// Settings shared by the coding agent integrations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    /// Off until the user opts in, because turning it on edits the agent's
    /// own configuration.
    pub enabled: bool,
    /// Animate while the agent is working.
    pub show_working: bool,
    pub announce_done: bool,
    pub announce_needs_input: bool,
    pub announce_failed: bool,
    /// Do not announce turns that finished faster than this.
    pub min_turn_seconds: u32,
    /// Include the project folder's name in bubbles and notifications.
    pub show_project: bool,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            enabled: false,
            show_working: true,
            announce_done: true,
            announce_needs_input: true,
            announce_failed: true,
            min_turn_seconds: 0,
            show_project: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub enabled: bool,
    pub on_done: bool,
    pub on_needs_input: bool,
    pub on_failed: bool,
    pub on_reminder: bool,
    pub sound: bool,
    /// Keep "needs you" notifications on screen until handled.
    pub sticky_needs_input: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true,
            on_done: true,
            on_needs_input: true,
            on_failed: true,
            on_reminder: true,
            sound: true,
            sticky_needs_input: true,
        }
    }
}

impl Config {
    /// A missing file means defaults; an invalid one is an error so that we
    /// never silently overwrite something the user edited by hand.
    pub fn load() -> Result<Self> {
        let path = paths::config_file();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Self::parse(&text).with_context(|| format!("invalid settings in {}", path.display()))
    }

    fn parse(text: &str) -> Result<Self> {
        let mut config: Self = toml::from_str(text)?;
        config.scale = if config.scale.is_finite() { config.scale.clamp(0.25, 2.0) } else { 0.6 };
        config.wander.speed = config.wander.speed.clamp(5, 400);
        config.wander.rest_seconds = config.wander.rest_seconds.clamp(1, 3600);
        config.bubbles.seconds = config.bubbles.seconds.clamp(1, 600);
        Ok(config)
    }

    pub fn save(&self) -> Result<()> {
        paths::write_atomic(&paths::config_file(), toml::to_string_pretty(self)?.as_bytes())
    }

    pub fn agent(&self, source: &str) -> Option<&Agent> {
        match source {
            "claude" => Some(&self.integrations.claude),
            "codex" => Some(&self.integrations.codex),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut config = Config::default();
        config.integrations.codex.min_turn_seconds = 12;
        config.installer.sources = vec![SourceId::Petdex];
        config.theme = Theme::Light;
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(Config::parse(&text).unwrap(), config);
    }

    #[test]
    fn partial_files_get_defaults_and_values_are_clamped() {
        let config = Config::parse("scale = 90.0\n[wander]\nenabled = false\n").unwrap();
        assert_eq!(config.scale, 2.0);
        assert!(!config.wander.enabled);
        assert_eq!(config.wander.speed, 45);
        assert!(config.tray.enabled);
        assert_eq!(config.theme, Theme::System);
    }
}
