//! Codex, through its `hooks.json`.

use std::{env, fs, path::PathBuf};

use super::{Payload, tool_kind};
use crate::{paths, sessions::EventKind};

/// Codex has no event for a failed turn.
pub const EVENTS: &[&str] = &[
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Stop",
    "Interrupt",
    "SessionEnd",
];

fn codex_home() -> PathBuf {
    env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| paths::home().join(".codex"))
}

pub fn hooks_file() -> PathBuf {
    codex_home().join("hooks.json")
}

pub fn kind(payload: &Payload) -> Option<EventKind> {
    Some(match payload.hook_event_name.as_str() {
        "UserPromptSubmit" => EventKind::TurnStarted,
        "PreToolUse" => tool_kind(payload, EventKind::ToolStarted),
        "PostToolUse" => tool_kind(payload, EventKind::ToolFinished),
        "PermissionRequest" => EventKind::NeedsInput,
        "Stop" => EventKind::Done,
        "Interrupt" => EventKind::Interrupted,
        "SessionEnd" => EventKind::SessionEnded,
        _ => return None,
    })
}

pub fn note() -> Option<String> {
    let disabled = fs::read_to_string(codex_home().join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|config| config.get("features")?.get("hooks")?.as_bool())
        == Some(false);
    Some(if disabled {
        "Hooks are turned off in Codex's config.toml ([features] hooks = false).".into()
    } else {
        // Codex does not document where it records trust, so we cannot check.
        "Codex ignores new hooks until you trust them: run /hooks in Codex once.".into()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{AgentId, parse};
    use super::*;

    #[test]
    fn maps_hook_events() {
        let kind = |name: &str| {
            parse(AgentId::Codex, &format!(r#"{{"session_id":"s","hook_event_name":"{name}"}}"#))
                .map(|e| e.kind)
        };
        assert_eq!(kind("UserPromptSubmit"), Some(EventKind::TurnStarted));
        assert_eq!(kind("PermissionRequest"), Some(EventKind::NeedsInput));
        assert_eq!(kind("Stop"), Some(EventKind::Done));
        assert_eq!(kind("PreCompact"), None);
        assert!(EVENTS.iter().all(|event| kind(event).is_some()));
    }
}
