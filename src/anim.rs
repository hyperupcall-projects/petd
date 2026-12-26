//! The animation vocabulary of the Codex pet format.

use std::{collections::BTreeMap, str::FromStr};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

pub const CELL_W: u32 = 192;
pub const CELL_H: u32 = 208;
/// Columns in a Codex sheet.
pub const COLUMNS: u32 = 8;
/// Version 1 sheets have nine rows. Version 2 adds two rows of look
/// directions, which need the global cursor position that Wayland does not
/// expose, so petd only plays the nine shared rows.
pub const ROWS_V1: u32 = 9;
pub const ROWS_V2: u32 = 11;

/// An expression requested by a person or a website.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Emotion {
    Happiness,
    Sadness,
    Fear,
    Anger,
    Surprise,
    Disgust,
}

impl Emotion {
    pub const ALL: [Self; 6] =
        [Self::Happiness, Self::Sadness, Self::Fear, Self::Anger, Self::Surprise, Self::Disgust];

    pub fn label(self) -> &'static str {
        match self {
            Self::Happiness => "Happiness",
            Self::Sadness => "Sadness",
            Self::Fear => "Fear",
            Self::Anger => "Anger",
            Self::Surprise => "Surprise",
            Self::Disgust => "Disgust",
        }
    }

    fn default_animation(self) -> Option<Anim> {
        match self {
            Self::Happiness => Some(Anim::Waving),
            Self::Sadness => Some(Anim::Failed),
            Self::Fear => Some(Anim::Waiting),
            Self::Surprise => Some(Anim::Jumping),
            Self::Anger | Self::Disgust => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Anim {
    Idle,
    RunningRight,
    RunningLeft,
    Waving,
    Jumping,
    Failed,
    Waiting,
    /// Working hard at a task; not locomotion.
    Running,
    Review,
}

impl Anim {
    /// In sheet row order.
    pub const ALL: [Self; 9] = [
        Self::Idle,
        Self::RunningRight,
        Self::RunningLeft,
        Self::Waving,
        Self::Jumping,
        Self::Failed,
        Self::Waiting,
        Self::Running,
        Self::Review,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::RunningRight => "running-right",
            Self::RunningLeft => "running-left",
            Self::Waving => "waving",
            Self::Jumping => "jumping",
            Self::Failed => "failed",
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Review => "review",
        }
    }
}

impl FromStr for Anim {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match Self::ALL.into_iter().find(|a| a.name() == s) {
            Some(anim) => Ok(anim),
            None => bail!(
                "unknown animation {s:?}; use one of: {}",
                Self::ALL.map(Self::name).join(", ")
            ),
        }
    }
}

/// One row of a sheet: which row, and how long each frame shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub row: u32,
    pub frames_ms: Vec<u32>,
}

/// Where each animation lives in a sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub columns: u32,
    pub rows: u32,
    pub tracks: BTreeMap<Anim, Track>,
    /// When supplied, this map describes all of the pet's supported emotions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emotions: Option<BTreeMap<Emotion, Anim>>,
}

impl Layout {
    /// The fixed layout and timing of Codex sheets.
    pub fn codex(rows: u32) -> Self {
        let tracks = Anim::ALL.into_iter().enumerate().map(|(row, anim)| {
            let frames_ms = match anim {
                Anim::Idle => vec![280, 110, 110, 140, 140, 320],
                Anim::RunningRight | Anim::RunningLeft => timing(8, 120, 220),
                Anim::Waving => timing(4, 140, 280),
                Anim::Jumping => timing(5, 140, 280),
                Anim::Failed => timing(8, 140, 240),
                Anim::Waiting => timing(6, 150, 260),
                Anim::Running => timing(6, 120, 220),
                Anim::Review => timing(6, 150, 280),
            };
            (anim, Track { row: row as u32, frames_ms })
        });
        Self { columns: COLUMNS, rows, tracks: tracks.collect(), emotions: None }
    }

    pub fn emotion_animation(&self, emotion: Emotion) -> Option<Anim> {
        match &self.emotions {
            Some(emotions) => emotions.get(&emotion).copied(),
            None => emotion.default_animation(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.columns * CELL_W, self.rows * CELL_H)
    }

    pub fn is_valid(&self) -> bool {
        (1..=48).contains(&self.columns)
            && (1..=ROWS_V2).contains(&self.rows)
            && self.tracks.contains_key(&Anim::Idle)
            && self.tracks.values().all(|t| {
                t.row < self.rows
                    && (1..=self.columns as usize).contains(&t.frames_ms.len())
                    && t.frames_ms.iter().all(|ms| (10..=10_000).contains(ms))
            })
    }
}

fn timing(frames: usize, each: u32, last: u32) -> Vec<u32> {
    let mut timing = vec![each; frames];
    timing[frames - 1] = last;
    timing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_layouts_match_the_published_sheet_sizes() {
        assert_eq!(Layout::codex(ROWS_V1).size(), (1536, 1872));
        assert_eq!(Layout::codex(ROWS_V2).size(), (1536, 2288));
        assert!(Layout::codex(ROWS_V1).is_valid());
        assert!(Layout::codex(ROWS_V2).is_valid());
    }
}
