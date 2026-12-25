//! Editing hook configuration. Claude Code and Codex use the same JSON shape:
//! `{"hooks": {"Event": [{"hooks": [{"type": "command", ...}]}]}}`.
//!
//! Only entries that run `petd hook <agent>` are ever touched.

use std::{fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};

use crate::paths;

/// Seconds. Codex allows at most 3 for some events.
const TIMEOUT: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookStatus {
    Missing,
    Installed,
    /// Ours, but incomplete or pointing at another petd binary.
    Outdated,
    Unreadable(String),
}

/// The shell command that agents run.
pub fn command(petd: &Path, agent: &str) -> String {
    let path = petd.to_string_lossy();
    format!("'{}' hook {agent}", path.replace('\'', r"'\''"))
}

fn is_ours(hook: &Value, agent: &str) -> bool {
    hook["command"].as_str().is_some_and(|command| {
        command.strip_suffix(&format!(" hook {agent}")).is_some_and(|binary| {
            binary.trim_end_matches('\'').ends_with("/petd") || binary == "petd"
        })
    })
}

/// The commands of our entries for one event.
fn ours(settings: &Map<String, Value>, event: &str, agent: &str) -> Vec<String> {
    let groups = settings.get("hooks").and_then(|h| h.get(event)).and_then(Value::as_array);
    groups
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("hooks")?.as_array())
        .flatten()
        .filter(|hook| is_ours(hook, agent))
        .filter_map(|hook| hook["command"].as_str().map(str::to_owned))
        .collect()
}

fn read(path: &Path) -> Result<Map<String, Value>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let settings: Map<String, Value> = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON, so it was left alone", path.display()))?;
    // Refuse shapes we do not understand instead of guessing.
    if let Some(hooks) = settings.get("hooks") {
        let known =
            hooks.as_object().is_some_and(|events| events.values().all(|groups| groups.is_array()));
        ensure!(known, "{} has hooks in an unknown format, so it was left alone", path.display());
    }
    Ok(settings)
}

fn write(path: &Path, settings: &Map<String, Value>) -> Result<()> {
    let mut text = serde_json::to_string_pretty(settings)?;
    text.push('\n');
    paths::write_atomic(path, text.as_bytes())
}

/// Removes our entries and any containers that this leaves empty.
fn strip(settings: &mut Map<String, Value>, agent: &str) -> bool {
    let Some(events) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    events.retain(|_, groups| {
        let Some(groups) = groups.as_array_mut() else { return true };
        let mut touched = false;
        groups.retain_mut(|group| {
            let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = hooks.len();
            hooks.retain(|hook| !is_ours(hook, agent));
            let removed = hooks.len() != before;
            touched |= removed;
            !(removed && hooks.is_empty())
        });
        changed |= touched;
        !(touched && groups.is_empty())
    });
    if changed && events.is_empty() {
        settings.shift_remove("hooks");
    }
    changed
}

pub fn install(path: &Path, agent: &str, command: &str, events: &[&str]) -> Result<()> {
    // Codex asks the user to trust hooks again whenever they change, so do not
    // rewrite a file that is already right.
    let mut settings = read(path)?;
    let extra = settings.get("hooks").and_then(Value::as_object).is_some_and(|hooks| {
        hooks.keys().any(|e| !events.contains(&e.as_str()) && !ours(&settings, e, agent).is_empty())
    });
    if !extra && status(path, agent, command, events) == HookStatus::Installed {
        return Ok(());
    }
    strip(&mut settings, agent);
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("hooks is not an object")?;
    for event in events {
        hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("hook event is not a list")?
            .push(json!({
                "hooks": [{ "type": "command", "command": command, "timeout": TIMEOUT }]
            }));
    }
    write(path, &settings)
}

pub fn uninstall(path: &Path, agent: &str) -> Result<()> {
    let mut settings = read(path)?;
    if strip(&mut settings, agent) {
        write(path, &settings)?;
    }
    Ok(())
}

pub fn status(path: &Path, agent: &str, command: &str, events: &[&str]) -> HookStatus {
    let settings = match read(path) {
        Ok(settings) => settings,
        Err(e) => return HookStatus::Unreadable(format!("{e:#}")),
    };
    let found: Vec<_> = events.iter().map(|e| ours(&settings, e, agent)).collect();
    if found.iter().all(|commands| commands == &[command]) {
        HookStatus::Installed
    } else if found.iter().all(Vec::is_empty) {
        HookStatus::Missing
    } else {
        HookStatus::Outdated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENTS: &[&str] = &["UserPromptSubmit", "Stop"];
    const COMMAND: &str = "'/opt/petd' hook claude";

    fn file(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, content).unwrap();
        (dir, path)
    }

    #[test]
    fn install_then_uninstall_restores_the_file() {
        let original = r#"{
  "model": "opus",
  "hooks": {
    "Stop": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "say done"
          }
        ]
      }
    ]
  },
  "env": {
    "A": "1"
  }
}
"#;
        let (_dir, path) = file(original);
        assert_eq!(status(&path, "claude", COMMAND, EVENTS), HookStatus::Missing);
        install(&path, "claude", COMMAND, EVENTS).unwrap();
        assert_eq!(status(&path, "claude", COMMAND, EVENTS), HookStatus::Installed);
        assert!(fs::read_to_string(&path).unwrap().contains("say done"));
        uninstall(&path, "claude").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn events_we_no_longer_want_are_removed() {
        let (_dir, path) = file("{}");
        install(&path, "claude", COMMAND, &["Stop", "Interrupt"]).unwrap();
        install(&path, "claude", COMMAND, &["Stop"]).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("Interrupt"));
    }

    #[test]
    fn installing_twice_changes_nothing_and_moves_are_repaired() {
        let (_dir, path) = file("{}");
        install(&path, "claude", COMMAND, EVENTS).unwrap();
        let once = fs::read_to_string(&path).unwrap();
        install(&path, "claude", COMMAND, EVENTS).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), once);

        let moved = "'/usr/bin/petd' hook claude";
        assert_eq!(status(&path, "claude", moved, EVENTS), HookStatus::Outdated);
        install(&path, "claude", moved, EVENTS).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("hook claude").count(), EVENTS.len());
    }

    #[test]
    fn creates_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/hooks.json");
        install(&path, "codex", "'/opt/petd' hook codex", EVENTS).unwrap();
        assert_eq!(status(&path, "codex", "'/opt/petd' hook codex", EVENTS), HookStatus::Installed);
    }

    #[test]
    fn files_we_do_not_understand_are_left_alone() {
        for content in ["{ // comment\n}", r#"{"hooks": []}"#, r#"{"hooks": {"Stop": {}}}"#] {
            let (_dir, path) = file(content);
            assert!(install(&path, "claude", COMMAND, EVENTS).is_err());
            assert!(uninstall(&path, "claude").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
        }
    }

    #[test]
    fn only_our_command_is_recognised() {
        let ours = |c: &str| is_ours(&json!({ "command": c }), "claude");
        assert!(ours("'/home/a b/petd' hook claude"));
        assert!(!ours("'/opt/petd' hook codex"));
        assert!(!ours("/opt/notpetd hook claude"));
        assert!(!ours("echo petd"));
    }

    #[test]
    fn paths_are_quoted_for_the_shell() {
        let command = command(Path::new("/tmp/it's here/petd"), "claude");
        assert_eq!(command, r"'/tmp/it'\''s here/petd' hook claude");
        assert!(is_ours(&json!({ "command": command }), "claude"));
    }
}
