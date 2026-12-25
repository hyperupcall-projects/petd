//! Claude Code, through hooks in its `settings.json`.

use std::{
    env, fs,
    path::PathBuf,
    process::{Command, Stdio},
};

use serde_json::Value;

use super::{Payload, tool_kind};
use crate::{paths, sessions::EventKind};

pub const EVENTS: &[&str] = &[
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Notification",
    "Stop",
    "StopFailure",
    "SessionEnd",
];

/// Claude Code warns about hook events it does not know, so this one is only
/// installed for versions that have it.
const INTERRUPT_SINCE: [u32; 3] = [2, 1, 335];

pub fn events_to_install() -> Vec<&'static str> {
    let mut events = EVENTS.to_vec();
    if installed_version().is_some_and(|version| version >= INTERRUPT_SINCE) {
        events.push("Interrupt");
    }
    events
}

fn installed_version() -> Option<[u32; 3]> {
    // Apps started from the desktop do not always have ~/.local/bin in PATH.
    ["claude".into(), paths::home().join(".local/bin/claude")].iter().find_map(|program| {
        let output = Command::new(program).arg("--version").stdin(Stdio::null()).output().ok()?;
        parse_version(&String::from_utf8_lossy(&output.stdout))
    })
}

/// Reads "2.1.316 (Claude Code)".
fn parse_version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split_whitespace().next()?.split('.').map(|part| part.parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

pub fn settings_file() -> PathBuf {
    env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths::home().join(".claude"))
        .join("settings.json")
}

pub fn kind(payload: &Payload) -> Option<EventKind> {
    Some(match payload.hook_event_name.as_str() {
        "UserPromptSubmit" => EventKind::TurnStarted,
        // These tools exist to ask the user something.
        "PreToolUse"
            if matches!(payload.tool_name.as_deref(), Some("AskUserQuestion" | "ExitPlanMode")) =>
        {
            EventKind::NeedsInput
        }
        "PreToolUse" => tool_kind(payload, EventKind::ToolStarted),
        "PostToolUse" | "PostToolUseFailure" => tool_kind(payload, EventKind::ToolFinished),
        "PermissionRequest" => EventKind::NeedsInput,
        // The types not listed here are informational.
        "Notification" => match payload.notification_type.as_deref()? {
            "permission_prompt"
            | "agent_needs_input"
            | "elicitation_dialog"
            | "elicitation_url_dialog" => EventKind::NeedsInput,
            "idle_prompt" => EventKind::AtPrompt,
            _ => return None,
        },
        "Stop" => EventKind::Done,
        "StopFailure" => EventKind::Failed,
        "Interrupt" => EventKind::Interrupted,
        "SessionEnd" => EventKind::SessionEnded,
        _ => return None,
    })
}

pub fn note() -> Option<String> {
    let settings: Value = serde_json::from_slice(&fs::read(settings_file()).ok()?).ok()?;
    (settings["disableAllHooks"] == true)
        .then(|| "Claude Code has \"disableAllHooks\" set, so petd will not hear from it.".into())
}

#[cfg(test)]
mod tests {
    use super::super::{AgentId, parse};
    use super::*;

    fn kind_of(fields: &str) -> Option<EventKind> {
        parse(AgentId::Claude, &format!(r#"{{"session_id":"s",{fields}}}"#)).map(|e| e.kind)
    }

    #[test]
    fn reads_versions() {
        assert_eq!(parse_version("2.1.316 (Claude Code)\n"), Some([2, 1, 316]));
        assert!(parse_version("2.1.335").unwrap() >= INTERRUPT_SINCE);
        assert!(parse_version("2.2.0").unwrap() >= INTERRUPT_SINCE);
        assert_eq!(parse_version("command not found"), None);
    }

    #[test]
    fn maps_hook_events() {
        for (fields, expected) in [
            (r#""hook_event_name":"UserPromptSubmit""#, Some(EventKind::TurnStarted)),
            (r#""hook_event_name":"PreToolUse","tool_name":"Bash""#, Some(EventKind::ToolStarted)),
            (
                r#""hook_event_name":"PreToolUse","tool_name":"AskUserQuestion""#,
                Some(EventKind::NeedsInput),
            ),
            (r#""hook_event_name":"PostToolUse","agent_id":"x""#, Some(EventKind::SubagentActive)),
            (
                r#""hook_event_name":"PermissionRequest","tool_name":"Bash""#,
                Some(EventKind::NeedsInput),
            ),
            (
                r#""hook_event_name":"Notification","notification_type":"idle_prompt""#,
                Some(EventKind::AtPrompt),
            ),
            (r#""hook_event_name":"Notification","notification_type":"auth_success""#, None),
            (
                r#""hook_event_name":"Notification","notification_type":"permission_prompt""#,
                Some(EventKind::NeedsInput),
            ),
            (r#""hook_event_name":"Stop""#, Some(EventKind::Done)),
            (r#""hook_event_name":"StopFailure","error":"rate_limit""#, Some(EventKind::Failed)),
            (r#""hook_event_name":"SomethingNew""#, None),
        ] {
            assert_eq!(kind_of(fields), expected, "{fields}");
        }
    }
}
