//! Everything petd connects to. Each module owns one integration:
//!
//! - [`claude`] and [`codex`] receive events through the agent's own hooks.
//! - [`notifications`] sends desktop notifications.

mod claude;
mod codex;
mod hooks;
pub mod notifications;

use std::{io::Read, path::Path, path::PathBuf};

use anyhow::Result;
use serde::Deserialize;

pub use hooks::HookStatus;

use crate::{
    config::Config,
    ipc::{self, Request},
    paths,
    sessions::{AgentEvent, EventKind},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentId {
    Claude,
    Codex,
}

impl AgentId {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    pub fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == key)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// The file our hooks are written to.
    pub fn hooks_file(self) -> PathBuf {
        match self {
            Self::Claude => claude::settings_file(),
            Self::Codex => codex::hooks_file(),
        }
    }

    /// The events that must be there for the integration to work.
    fn events(self) -> &'static [&'static str] {
        match self {
            Self::Claude => claude::EVENTS,
            Self::Codex => codex::EVENTS,
        }
    }

    fn command(self) -> Result<String> {
        Ok(hooks::command(&paths::sibling_binary("petd")?, self.key()))
    }

    pub fn status(self) -> HookStatus {
        match self.command() {
            Ok(command) => hooks::status(&self.hooks_file(), self.key(), &command, self.events()),
            Err(e) => HookStatus::Unreadable(format!("{e:#}")),
        }
    }

    pub fn install_hooks(self) -> Result<()> {
        let events = match self {
            Self::Claude => claude::events_to_install(),
            Self::Codex => codex::EVENTS.to_vec(),
        };
        hooks::install(&self.hooks_file(), self.key(), &self.command()?, &events)
    }

    pub fn remove_hooks(self) -> Result<()> {
        hooks::uninstall(&self.hooks_file(), self.key())
    }

    /// Turns the integration on or off: the hooks and the setting together.
    pub fn set_enabled(self, config: &mut Config, enabled: bool) -> Result<()> {
        if enabled {
            self.install_hooks()?;
        } else {
            self.remove_hooks()?;
        }
        match self {
            Self::Claude => config.integrations.claude.enabled = enabled,
            Self::Codex => config.integrations.codex.enabled = enabled,
        }
        Ok(())
    }

    /// Something the user still has to do or know, beyond our own hooks.
    pub fn note(self) -> Option<String> {
        match self {
            Self::Claude => claude::note(),
            Self::Codex => codex::note(),
        }
    }
}

/// The few hook payload fields we look at. Prompts, replies and tool input are
/// skipped while parsing and never leave this process.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Payload {
    hook_event_name: String,
    session_id: String,
    cwd: Option<PathBuf>,
    tool_name: Option<String>,
    notification_type: Option<String>,
    /// Set when the event comes from a subagent.
    agent_id: Option<String>,
}

/// Entry point of `petd hook <agent>`. Agents wait for this, so it stays
/// quick and never fails loudly.
///
/// Hooks run synchronously rather than with `async: true`, because background
/// hooks can overtake each other and leave the pet working forever. The time
/// spent here is a few milliseconds, and the socket timeouts bound it.
pub fn run_hook(agent: AgentId) {
    let mut input = Vec::new();
    // Always drain stdin, or the agent could see a broken pipe.
    let _ = std::io::stdin().lock().read_to_end(&mut input);
    let payload: Payload = serde_json::from_slice(&input).unwrap_or_default();
    // Codex requires JSON on stdout from its Stop hook; this means "carry on".
    if agent == AgentId::Codex && payload.hook_event_name == "Stop" {
        println!("{{}}");
    }
    if let Some(event) = translate(agent, payload) {
        // petd not running is normal.
        let _ = ipc::post(&Request::Event { event });
    }
}

fn translate(agent: AgentId, payload: Payload) -> Option<AgentEvent> {
    let kind = match agent {
        AgentId::Claude => claude::kind(&payload),
        AgentId::Codex => codex::kind(&payload),
    }?;
    Some(AgentEvent {
        source: agent.key().into(),
        project: payload.cwd.as_deref().and_then(project_name),
        session: payload.session_id,
        kind,
    })
}

/// Tool activity means the same in both agents.
fn tool_kind(payload: &Payload, kind: EventKind) -> EventKind {
    if payload.agent_id.is_some() { EventKind::SubagentActive } else { kind }
}

fn project_name(cwd: &Path) -> Option<String> {
    crate::install::clean(&cwd.file_name()?.to_string_lossy(), 60)
}

/// Reads a JSON test payload the way `run_hook` would.
#[cfg(test)]
fn parse(agent: AgentId, json: &str) -> Option<AgentEvent> {
    translate(agent, serde_json::from_str(json).expect("test payload is valid"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_carry_no_private_content() {
        let event = parse(
            AgentId::Claude,
            r#"{"hook_event_name":"UserPromptSubmit","session_id":"s","cwd":"/home/me/secret-parent/app",
                "prompt":"my password is hunter2","transcript_path":"/home/me/t.jsonl"}"#,
        )
        .unwrap();
        assert_eq!(event.project.as_deref(), Some("app"));
        let wire = serde_json::to_string(&Request::Event { event }).unwrap();
        for private in ["hunter2", "secret-parent", "transcript"] {
            assert!(!wire.contains(private), "{wire}");
        }
    }
}
