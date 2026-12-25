//! What every coding agent session is doing, merged into one mood.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

/// Something an agent did. This is everything the hooks pass on: no prompts,
/// replies, commands or file names.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentEvent {
    /// "claude", "codex" or "command".
    pub source: String,
    pub session: String,
    pub kind: EventKind,
    /// Name of the project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// The user sent a prompt.
    TurnStarted,
    /// A tool is starting. Says nothing about pending questions, because
    /// agents run tools in parallel.
    ToolStarted,
    /// A tool finished, so any question about it has been answered.
    ToolFinished,
    /// A background subagent is busy; the main turn may already be over.
    SubagentActive,
    NeedsInput,
    Done,
    Failed,
    /// The user stopped the turn.
    Interrupted,
    /// The agent sits at an empty prompt, so no turn is running any more.
    AtPrompt,
    SessionEnded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    // In increasing priority, the order Codex uses for its own pets.
    Idle,
    Working,
    Done,
    Failed,
    NeedsInput,
}

impl Status {
    /// The status once the user has looked at it.
    fn seen(self) -> Self {
        match self {
            Self::Done | Self::Failed => Self::Idle,
            Self::NeedsInput => Self::Working,
            other => other,
        }
    }
}

/// Unread results stop taking over the pet after this long.
const UNREAD_FOR: Duration = Duration::from_secs(5 * 60);
/// An agent this quiet is taken to have stopped: Claude Code before 2.1.335 does
/// not report a turn stopped with Esc. Its tools run for 10 minutes at most, and
/// any later event makes the session count as working again.
const QUIET_AFTER: Duration = Duration::from_secs(11 * 60);
/// Sessions killed without saying goodbye are forgotten after this long.
const STALE_AFTER: Duration = Duration::from_secs(45 * 60);
/// A session that ends this soon after its turn was a one-off run such as
/// `claude -p`. Nobody has seen the result yet.
const ONE_OFF: Duration = Duration::from_secs(3);
const MAX_SESSIONS: usize = 200;

#[derive(Debug)]
struct Session {
    status: Status,
    project: Option<String>,
    turn_started: Option<Instant>,
    changed: Instant,
    last_event: Instant,
    /// Over, and only kept because its result is unread.
    ended: bool,
}

/// A change worth telling the user about.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub source: String,
    pub session: String,
    pub project: Option<String>,
    pub status: Status,
    /// Unknown when petd started halfway through the turn.
    pub turn: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct Sessions(BTreeMap<(String, String), Session>);

/// A line in the menu.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub source: String,
    pub project: Option<String>,
    pub status: Status,
}

impl Sessions {
    /// Applies an event and reports a status change, if there was one.
    pub fn apply(&mut self, event: AgentEvent, now: Instant) -> Option<Change> {
        let key = (event.source, event.session);
        if event.kind == EventKind::SessionEnded {
            let session = self.0.get_mut(&key)?;
            if matches!(session.status, Status::Done | Status::Failed)
                && now.saturating_duration_since(session.changed) < ONE_OFF
            {
                session.ended = true;
                return None;
            }
            let old = self.0.remove(&key)?;
            return (old.status != Status::Idle).then_some(Change {
                source: key.0,
                session: key.1,
                project: old.project,
                status: Status::Idle,
                turn: None,
            });
        }
        if !self.0.contains_key(&key) && self.0.len() >= MAX_SESSIONS {
            return None;
        }

        let session = self.0.entry(key.clone()).or_insert(Session {
            status: Status::Idle,
            project: None,
            turn_started: None,
            changed: now,
            last_event: now,
            ended: false,
        });
        session.last_event = now;
        session.ended = false;
        if event.project.is_some() {
            session.project = event.project;
        }

        let old = session.status;
        let new = match event.kind {
            EventKind::TurnStarted => {
                session.turn_started = Some(now);
                Status::Working
            }
            EventKind::ToolStarted if old == Status::NeedsInput => old,
            EventKind::ToolStarted | EventKind::ToolFinished => Status::Working,
            EventKind::SubagentActive => old,
            EventKind::NeedsInput => Status::NeedsInput,
            EventKind::Done => Status::Done,
            EventKind::Failed => Status::Failed,
            EventKind::Interrupted => Status::Idle,
            EventKind::AtPrompt if old == Status::Working => Status::Idle,
            EventKind::AtPrompt => old,
            EventKind::SessionEnded => unreachable!("handled above"),
        };
        // Finishing twice is news again; working twice is not.
        let repeat_is_news = event.kind == EventKind::Done && session.turn_started.is_some();
        if new == old && !repeat_is_news {
            return None;
        }
        session.status = new;
        session.changed = now;
        let turn = session.turn_started.map(|t| now.saturating_duration_since(t));
        if matches!(new, Status::Done | Status::Failed | Status::Idle) {
            session.turn_started = None;
        }
        Some(Change {
            source: key.0,
            session: key.1,
            project: session.project.clone(),
            status: new,
            turn,
        })
    }

    /// The user has seen the pet: results are read, and a question is assumed
    /// to be answered. Agents do not report when a permission is granted, only
    /// when the tool finishes, so this also ends a "needs you" early.
    pub fn acknowledge(&mut self) {
        for session in self.0.values_mut() {
            session.status = session.status.seen();
        }
    }

    /// Treats one session's result or question as seen.
    pub fn dismiss(&mut self, source: &str, session: &str) {
        if let Some(session) = self.0.get_mut(&(source.to_owned(), session.to_owned())) {
            session.status = session.status.seen();
        }
    }

    /// Ages out old results and dead sessions. Returns true if anything changed.
    pub fn expire(&mut self, now: Instant) -> bool {
        let before = self.0.len();
        self.0.retain(|_, s| now.saturating_duration_since(s.last_event) < STALE_AFTER);
        let mut changed = self.0.len() != before;
        for ((source, _), session) in &mut self.0 {
            let old = match session.status {
                Status::Done | Status::Failed => {
                    now.saturating_duration_since(session.changed) >= UNREAD_FOR
                }
                // `petd run` always reports the end, however long it takes.
                Status::Working if source != "command" => {
                    now.saturating_duration_since(session.last_event) >= QUIET_AFTER
                }
                _ => false,
            };
            if old {
                session.status = Status::Idle;
                changed = true;
            }
        }
        self.0.retain(|_, s| !(s.ended && s.status == Status::Idle));
        changed
    }

    /// Forgets every session of an integration that was turned off.
    pub fn forget_source(&mut self, source: &str) {
        self.0.retain(|(s, _), _| s != source);
    }

    /// The most pressing status, counting `Working` only for sources where the
    /// user wants to see it.
    pub fn overall(&self, show_working: impl Fn(&str) -> bool) -> Status {
        self.0
            .iter()
            .filter(|((source, _), s)| s.status != Status::Working || show_working(source))
            .map(|(_, s)| s.status)
            .max()
            .unwrap_or(Status::Idle)
    }

    /// Active sessions, most pressing first.
    pub fn summaries(&self) -> Vec<Summary> {
        let mut active: Vec<_> = self.0.iter().filter(|(_, s)| s.status != Status::Idle).collect();
        active.sort_by_key(|(_, s)| std::cmp::Reverse((s.status, s.changed)));
        active
            .into_iter()
            .map(|((source, _), s)| Summary {
                source: source.clone(),
                project: s.project.clone(),
                status: s.status,
            })
            .collect()
    }
}

/// How a source is called in text shown to the user.
pub fn source_name(source: &str) -> &str {
    match source {
        "claude" => "Claude",
        "codex" => "Codex",
        "command" => "Command",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::EventKind::*;
    use super::*;

    fn event(session: &str, kind: EventKind) -> AgentEvent {
        AgentEvent { source: "claude".into(), session: session.into(), kind, project: None }
    }

    /// Feeds events one second apart and returns the statuses announced.
    fn run(sessions: &mut Sessions, start: Instant, events: &[(&str, EventKind)]) -> Vec<Status> {
        let at = |i| start + Duration::from_secs(i as u64);
        events
            .iter()
            .enumerate()
            .filter_map(|(i, (s, k))| sessions.apply(event(s, *k), at(i)))
            .map(|c| c.status)
            .collect()
    }

    #[test]
    fn a_turn_with_a_permission_prompt() {
        let mut sessions = Sessions::default();
        let changes = run(
            &mut sessions,
            Instant::now(),
            &[
                ("a", TurnStarted),
                ("a", ToolStarted),
                ("a", NeedsInput),
                ("a", ToolStarted), // parallel tool: the question is still open
                ("a", ToolFinished),
                ("a", Done),
            ],
        );
        let expected = [Status::Working, Status::NeedsInput, Status::Working, Status::Done];
        assert_eq!(changes, expected);
    }

    #[test]
    fn needing_input_beats_everything_else() {
        let mut sessions = Sessions::default();
        run(
            &mut sessions,
            Instant::now(),
            &[("a", NeedsInput), ("b", TurnStarted), ("c", Failed), ("d", Done)],
        );
        assert_eq!(sessions.overall(|_| true), Status::NeedsInput);
        let order: Vec<_> = sessions.summaries().iter().map(|s| s.status).collect();
        assert_eq!(order, [Status::NeedsInput, Status::Failed, Status::Done, Status::Working]);
    }

    #[test]
    fn one_session_finishing_does_not_hide_another() {
        let mut sessions = Sessions::default();
        run(&mut sessions, Instant::now(), &[("a", NeedsInput), ("b", TurnStarted), ("b", Done)]);
        assert_eq!(sessions.overall(|_| true), Status::NeedsInput);
    }

    #[test]
    fn background_subagents_do_not_reopen_a_finished_turn() {
        let mut sessions = Sessions::default();
        run(
            &mut sessions,
            Instant::now(),
            &[("a", TurnStarted), ("a", Done), ("a", SubagentActive)],
        );
        assert_eq!(sessions.overall(|_| true), Status::Done);
    }

    #[test]
    fn reports_turn_length_and_repeated_finishes() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut sessions = Sessions::default();
        sessions.apply(event("a", TurnStarted), at(0));
        assert_eq!(
            sessions.apply(event("a", Done), at(9)).unwrap().turn,
            Some(Duration::from_secs(9))
        );
        assert_eq!(sessions.apply(event("a", Done), at(10)), None, "duplicate hook");
        assert_eq!(sessions.apply(event("b", Done), at(11)).unwrap().turn, None, "joined midway");
    }

    #[test]
    fn a_one_off_run_leaves_its_result_until_seen() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut sessions = Sessions::default();
        sessions.apply(event("a", TurnStarted), at(0));
        sessions.apply(event("a", Done), at(9));
        assert_eq!(sessions.apply(event("a", SessionEnded), at(10)), None);
        assert_eq!(sessions.overall(|_| true), Status::Done);
        sessions.acknowledge();
        sessions.expire(at(11));
        assert!(sessions.0.is_empty());

        // Someone who closes the agent later has seen the result.
        sessions.apply(event("b", Done), at(20));
        let change = sessions.apply(event("b", SessionEnded), at(30)).unwrap();
        assert_eq!(change.status, Status::Idle);
        assert!(sessions.0.is_empty());
    }

    #[test]
    fn an_empty_prompt_ends_a_stopped_turn_only() {
        let mut sessions = Sessions::default();
        let events = [("a", TurnStarted), ("a", AtPrompt), ("b", Done), ("b", AtPrompt)];
        let changes = run(&mut sessions, Instant::now(), &events);
        assert_eq!(changes, [Status::Working, Status::Idle, Status::Done]);
        let mut sessions = Sessions::default();
        run(&mut sessions, Instant::now(), &[("a", NeedsInput), ("a", AtPrompt)]);
        assert_eq!(sessions.overall(|_| true), Status::NeedsInput);
    }

    #[test]
    fn a_silent_turn_ends_but_can_come_back() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        let mut sessions = Sessions::default();
        sessions.apply(event("a", TurnStarted), at(0));
        sessions.apply(AgentEvent { source: "command".into(), ..event("b", TurnStarted) }, at(0));
        assert!(!sessions.expire(at(10)), "a tool may still be running");
        assert!(sessions.expire(at(12)));
        let working: Vec<_> = sessions.summaries().into_iter().map(|s| s.source).collect();
        assert_eq!(working, ["command"]);
        let change = sessions.apply(event("a", Done), at(20)).unwrap();
        assert_eq!((change.status, change.turn), (Status::Done, Some(at(20) - at(0))));
    }

    #[test]
    fn acknowledging_clears_attention() {
        let now = Instant::now();
        let mut sessions = Sessions::default();
        run(&mut sessions, now, &[("a", NeedsInput), ("b", Done), ("c", Failed)]);
        sessions.acknowledge();
        assert_eq!(sessions.overall(|_| true), Status::Working);
        assert_eq!(sessions.overall(|_| false), Status::Idle);
    }

    #[test]
    fn old_results_and_dead_sessions_expire() {
        let now = Instant::now();
        let mut sessions = Sessions::default();
        run(&mut sessions, now, &[("a", Done), ("b", TurnStarted)]);
        assert!(!sessions.expire(now + Duration::from_secs(60)));
        assert!(sessions.expire(now + UNREAD_FOR + Duration::from_secs(5)));
        assert_eq!(sessions.overall(|_| true), Status::Working);
        assert!(sessions.expire(now + STALE_AFTER + Duration::from_secs(5)));
        assert_eq!(sessions.overall(|_| true), Status::Idle);
    }

    #[test]
    fn ending_a_session_clears_its_attention() {
        let mut sessions = Sessions::default();
        let changes = run(&mut sessions, Instant::now(), &[("a", NeedsInput), ("a", SessionEnded)]);
        assert_eq!(changes, [Status::NeedsInput, Status::Idle]);
        assert!(sessions.summaries().is_empty());
    }
}
