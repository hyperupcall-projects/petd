//! Reminders that survive restarts.

use std::{fs, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use jiff::{SignedDuration, Timestamp, ZonedDateTime, civil::Time, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::paths;

const MAX_REMINDERS: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: u64,
    pub text: String,
    /// Unix seconds.
    pub due: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<Repeat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    /// Every so many seconds.
    Every(i64),
    /// At the same wall-clock time each day, across clock changes.
    Daily,
}

/// A reminder that is going off.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub text: String,
    /// It should have gone off while petd was not running or the computer was
    /// asleep.
    pub missed: bool,
}

#[derive(Debug, Default)]
pub struct Reminders {
    list: Vec<Reminder>,
    path: Option<PathBuf>,
}

impl Reminders {
    pub fn load() -> Result<Self> {
        let path = paths::state_dir().join("reminders.json");
        let list = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid reminders in {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Ok(Self { list, path: Some(path) })
    }

    /// Like `load`, but moves a damaged file aside, starts with an empty list
    /// and describes what happened.
    pub fn load_or_reset() -> Result<(Self, Option<String>)> {
        let error = match Self::load() {
            Ok(reminders) => return Ok((reminders, None)),
            Err(e) => e,
        };
        let path = paths::state_dir().join("reminders.json");
        let aside = path.with_extension("json.broken");
        fs::rename(&path, &aside).with_context(|| format!("cannot move {}", path.display()))?;
        let text = format!("{error:#}. I kept the old file as {}.", aside.display());
        Ok((Self { list: Vec::new(), path: Some(path) }, Some(text)))
    }

    fn save(&self) -> Result<()> {
        match &self.path {
            Some(path) => paths::write_atomic(path, &serde_json::to_vec_pretty(&self.list)?),
            None => Ok(()),
        }
    }

    pub fn list(&self) -> &[Reminder] {
        &self.list
    }

    pub fn add(&mut self, text: &str, due: i64, repeat: Option<Repeat>) -> Result<Reminder> {
        let text = crate::install::clean(text, 200).context("the reminder has no text")?;
        ensure!(self.list.len() < MAX_REMINDERS, "too many reminders");
        if let Some(Repeat::Every(seconds)) = repeat {
            ensure!(seconds >= 60, "reminders can repeat at most once a minute");
        }
        let id = self.list.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let reminder = Reminder { id, text, due, repeat };
        self.list.push(reminder.clone());
        self.list.sort_by_key(|r| r.due);
        self.save()?;
        Ok(reminder)
    }

    pub fn remove(&mut self, id: u64) -> Result<()> {
        let before = self.list.len();
        self.list.retain(|r| r.id != id);
        ensure!(self.list.len() < before, "there is no reminder {id}");
        self.save()
    }

    pub fn next_due(&self) -> Option<i64> {
        self.list.iter().map(|r| r.due).min()
    }

    /// Takes the reminders that are due and schedules the next occurrence of
    /// repeating ones. Occurrences missed in the meantime collapse into one.
    pub fn take_due(&mut self, now: i64) -> Vec<Due> {
        let mut due = Vec::new();
        self.list.retain_mut(|r| {
            if r.due > now {
                return true;
            }
            due.push(Due { text: r.text.clone(), missed: now - r.due > 120 });
            match r.repeat.and_then(|repeat| next_occurrence(r.due, repeat, now)) {
                Some(next) => {
                    r.due = next;
                    true
                }
                None => false,
            }
        });
        if !due.is_empty() {
            self.list.sort_by_key(|r| r.due);
            // Telling the user matters more than remembering that we did.
            if let Err(e) = self.save() {
                eprintln!("petd: cannot save the reminders: {e:#}");
            }
        }
        due
    }
}

fn next_occurrence(due: i64, repeat: Repeat, now: i64) -> Option<i64> {
    match repeat {
        Repeat::Every(seconds) if seconds > 0 => Some(due + ((now - due) / seconds + 1) * seconds),
        Repeat::Every(_) => None,
        Repeat::Daily => {
            let time =
                Timestamp::from_second(due).ok()?.to_zoned_datetime(TimeZone::system()).time();
            let now = Timestamp::from_second(now).ok()?.to_zoned_datetime(TimeZone::system());
            next_time_of_day(&now, time).ok().map(|z| z.timestamp().as_second())
        }
    }
}

fn next_time_of_day(now: &ZonedDateTime, time: Time) -> Result<ZonedDateTime> {
    let today = now.date().to_datetime(time).to_zoned_datetime(now.time_zone().clone())?;
    if &today > now {
        return Ok(today);
    }
    let tomorrow = now.date().tomorrow()?;
    Ok(tomorrow.to_datetime(time).to_zoned_datetime(now.time_zone().clone())?)
}

/// Understands "10m", "1h30m", "90" (minutes), "15:30" and "9am".
pub fn parse_when(input: &str) -> Result<i64> {
    parse_when_at(input, &ZonedDateTime::now())
}

fn parse_when_at(input: &str, now: &ZonedDateTime) -> Result<i64> {
    let input = input.trim().to_lowercase();
    if let Some(time) = parse_clock(&input) {
        return Ok(next_time_of_day(now, time)?.timestamp().as_second());
    }
    let seconds = parse_duration(&input)?;
    Ok(now.timestamp().as_second() + seconds)
}

fn parse_clock(input: &str) -> Option<Time> {
    let (digits, offset) = match input {
        _ if input.ends_with("am") => (input.trim_end_matches("am").trim_end(), Some(0)),
        _ if input.ends_with("pm") => (input.trim_end_matches("pm").trim_end(), Some(12)),
        _ => (input, None),
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<i8>().ok()?, m.parse::<i8>().ok()?),
        None if offset.is_some() => (digits.parse::<i8>().ok()?, 0),
        _ => return None,
    };
    let hour = match offset {
        Some(offset) if (1..=12).contains(&hour) => hour % 12 + offset,
        Some(_) => return None,
        None => hour,
    };
    Time::new(hour, minute, 0, 0).ok()
}

/// Seconds in "10m", "1h30m", "2 hours" or a bare number of minutes.
pub fn parse_duration(input: &str) -> Result<i64> {
    let input = input.trim().to_lowercase();
    let hint = || format!("cannot understand {input:?}; try \"10m\", \"1h30m\" or \"15:30\"");
    let duration: SignedDuration = match input.parse::<i64>() {
        Ok(minutes) => SignedDuration::from_secs(minutes.checked_mul(60).with_context(hint)?),
        Err(_) => input.parse().ok().with_context(hint)?,
    };
    let seconds = duration.as_secs();
    if seconds < 1 {
        bail!("the time must be in the future");
    }
    ensure!(seconds <= 366 * 24 * 3600, "that is more than a year away");
    Ok(seconds)
}

/// "at 15:30", "tomorrow at 09:00" or "on 3 Mar at 09:00".
pub fn describe(due: i64) -> String {
    let now = ZonedDateTime::now();
    let Ok(at) = Timestamp::from_second(due).map(|t| t.to_zoned_datetime(TimeZone::system()))
    else {
        return "at an unknown time".into();
    };
    let format = if at.date() == now.date() {
        "at %H:%M"
    } else if now.date().tomorrow().is_ok_and(|t| at.date() == t) {
        "tomorrow at %H:%M"
    } else {
        "on %-d %b at %H:%M"
    };
    at.strftime(format).to_string()
}

pub fn now() -> i64 {
    Timestamp::now().as_second()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> ZonedDateTime {
        text.parse().unwrap()
    }

    #[test]
    fn parses_durations_and_clock_times() {
        let now = at("2026-03-10T14:00[Europe/Berlin]");
        let seconds = |s| parse_when_at(s, &now).unwrap() - now.timestamp().as_second();
        assert_eq!(seconds("10m"), 600);
        assert_eq!(seconds("1h30m"), 5400);
        assert_eq!(seconds("2 hours"), 7200);
        assert_eq!(seconds("5"), 300);
        assert_eq!(seconds("15:30"), 5400);
        assert_eq!(seconds("3pm"), 3600);
        assert_eq!(seconds("12am"), 10 * 3600);
        assert_eq!(seconds("14:00"), 24 * 3600, "a time that has passed means tomorrow");
        for bad in ["", "soon", "25:00", "13pm", "-5m", "0", "9999999h"] {
            assert!(parse_when_at(bad, &now).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn clock_times_respect_daylight_saving() {
        // Berlin skips an hour on 2026-03-29, so 09:00 is 14 hours after 18:00.
        let now = at("2026-03-28T18:00[Europe/Berlin]");
        let due = parse_when_at("09:00", &now).unwrap();
        assert_eq!(due - now.timestamp().as_second(), 14 * 3600);
    }

    #[test]
    fn repeating_reminders_collapse_missed_occurrences() {
        let mut reminders = Reminders::default();
        reminders.add("water", 1000, Some(Repeat::Every(600))).unwrap();
        reminders.add("once", 1000, None).unwrap();

        assert!(reminders.take_due(999).is_empty());
        let due = reminders.take_due(1000 + 1500);
        assert_eq!(due.len(), 2);
        assert!(due.iter().all(|d| d.missed));
        assert_eq!(reminders.list().len(), 1);
        assert_eq!(reminders.next_due(), Some(2800));
    }

    #[test]
    fn rejects_nonsense() {
        let mut reminders = Reminders::default();
        assert!(reminders.add("  ", 1, None).is_err());
        assert!(reminders.add("x", 1, Some(Repeat::Every(5))).is_err());
        assert!(reminders.remove(7).is_err());
    }
}
