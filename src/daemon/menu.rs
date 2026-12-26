//! The menu that opens when the pet is clicked.

use smithay_client_toolkit::shell::xdg::popup::Popup;
use tiny_skia::{Pixmap, Rect};

use super::{
    draw::{self, ACCENT, HOVER, INK, LINE, MUTED, PAPER},
    surface::Surface,
    text::{Font, Text, extent},
};
use crate::{
    anim::Emotion,
    sessions::{Status, Summary, source_name},
};

const WIDTH: f32 = 256.0;
/// Space around the card for its outline.
const EDGE: f32 = 3.0;
const PAD: f32 = 14.0;
const ROW: f32 = 30.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Settings(&'static str),
    ToggleWander,
    RemindIn(u32),
    Emote(Emotion),
    Show,
    Hide,
    Quit,
}

enum Part {
    Title(String),
    Note(String),
    Session(Summary),
    Line,
    Item {
        label: String,
        checked: Option<bool>,
        action: Action,
    },
    /// A label followed by small buttons.
    Chips {
        label: String,
        chips: Vec<(String, Action)>,
    },
}

impl Part {
    fn height(&self) -> f32 {
        match self {
            Self::Title(_) => 24.0,
            Self::Note(_) => 20.0,
            Self::Session(_) => 22.0,
            Self::Line => 11.0,
            Self::Item { .. } | Self::Chips { .. } => ROW,
        }
    }
}

/// What the menu shows.
pub struct Content {
    pub pet: String,
    pub greeting: String,
    pub sessions: Vec<Summary>,
    pub installer: bool,
    pub reminders: bool,
    pub wander: bool,
    /// Present on right click, with the expressions the current pet supports.
    pub emotions: Option<Vec<Emotion>>,
}

pub struct Menu {
    pub popup: Popup,
    pub surface: Surface,
    layout: Layout,
    hover: Option<usize>,
}

pub struct Layout {
    parts: Vec<Part>,
    /// Clickable areas in logical pixels.
    hits: Vec<(Rect, Action)>,
    pub size: (u32, u32),
}

impl Layout {
    pub fn new(content: Content) -> Self {
        let item = |label: &str, action| Part::Item { label: label.into(), checked: None, action };
        let mut parts = vec![Part::Title(content.pet), Part::Note(content.greeting)];
        let hidden = content.sessions.len().saturating_sub(4);
        parts.extend(content.sessions.into_iter().take(4).map(Part::Session));
        if hidden > 0 {
            parts.push(Part::Note(format!("and {hidden} more")));
        }
        parts.push(Part::Line);
        if content.reminders {
            let chips = [(5, "5m"), (15, "15m"), (30, "30m"), (60, "1h")];
            parts.push(Part::Chips {
                label: "Remind me".into(),
                chips: chips.map(|(m, label)| (label.into(), Action::RemindIn(m))).to_vec(),
            });
            parts.push(item("Reminders…", Action::Settings("reminders")));
        }
        if content.emotions.is_none() {
            parts.push(item("Change pet…", Action::Settings("pets")));
            if content.installer {
                parts.push(item("Pet Search…", Action::Settings("get")));
            }
            parts.push(Part::Item {
                label: "Wander around".into(),
                checked: Some(content.wander),
                action: Action::ToggleWander,
            });
        }
        parts.push(item("Settings…", Action::Settings("general")));
        parts.push(Part::Line);
        if let Some(supported) = content.emotions {
            parts.push(Part::Note("Temporary emotion".into()));
            for emotion in Emotion::ALL {
                if supported.contains(&emotion) {
                    parts.push(item(emotion.label(), Action::Emote(emotion)));
                } else {
                    parts.push(Part::Note(format!("{} · unavailable", emotion.label())));
                }
            }
            parts.push(Part::Line);
        }
        parts.push(item("Hide", Action::Hide));
        parts.push(item("Quit", Action::Quit));

        let mut hits = Vec::new();
        let mut y = EDGE + PAD - 4.0;
        for part in &parts {
            match part {
                Part::Item { action, .. } => {
                    hits.push((area(EDGE + 6.0, y, WIDTH - 12.0, ROW), action.clone()));
                }
                Part::Chips { chips, .. } => {
                    let (width, gap) = (31.0, 4.0);
                    let total = chips.len() as f32 * (width + gap) - gap;
                    let left = EDGE + WIDTH - 12.0 - total;
                    for (i, (_, action)) in chips.iter().enumerate() {
                        let x = left + i as f32 * (width + gap);
                        hits.push((area(x, y + 4.0, width, ROW - 8.0), action.clone()));
                    }
                }
                _ => {}
            }
            y += part.height();
        }
        let size = ((WIDTH + EDGE * 2.0) as u32, (y + PAD - 6.0 + EDGE).ceil() as u32);
        Self { parts, hits, size }
    }

    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let (x, y) = (x as f32, y as f32);
        self.hits
            .iter()
            .position(|(r, _)| x >= r.left() && x < r.right() && y >= r.top() && y < r.bottom())
    }

    fn draw(&self, map: &mut Pixmap, scale: f32, text: &mut Text, hover: Option<usize>) {
        let s = scale;
        let font = |size: f32, bold| Font { size: size * s, bold };
        let scaled = |r: &Rect| area(r.left() * s, r.top() * s, r.width() * s, r.height() * s);
        let card = area(
            EDGE * s,
            EDGE * s,
            map.width() as f32 - 2.0 * EDGE * s,
            map.height() as f32 - 2.0 * EDGE * s,
        );
        let card = draw::balloon(card, 16.0 * s, None);
        draw::stroke(map, &card, INK, 4.0 * s);
        draw::fill(map, &card, PAPER, 1.0);

        let left = EDGE + PAD;
        let width = WIDTH - 2.0 * PAD;
        let mut y = EDGE + PAD - 4.0;
        let mut index = 0;
        for part in &self.parts {
            let height = part.height();
            match part {
                Part::Title(label) => {
                    text_line(map, text, s, label, font(16.0, true), left, y, width, height, INK);
                }
                Part::Note(label) => {
                    text_line(
                        map,
                        text,
                        s,
                        label,
                        font(12.5, false),
                        left,
                        y,
                        width,
                        height,
                        MUTED,
                    );
                }
                Part::Session(summary) => {
                    let (color, what) = match summary.status {
                        Status::NeedsInput => (0xf5a623, "needs you"),
                        Status::Failed => (0xe5484d, "hit an error"),
                        Status::Done => (0x30a46c, "is done"),
                        Status::Working | Status::Idle => (0x6c8cff, "is working"),
                    };
                    let dot = draw::dot((left + 4.0) * s, (y + height / 2.0) * s, 4.0 * s);
                    draw::fill(map, &dot, color, 1.0);
                    let name = source_name(&summary.source);
                    let label = match &summary.project {
                        Some(project) => format!("{name} {what} · {project}"),
                        None => format!("{name} {what}"),
                    };
                    text_line(
                        map,
                        text,
                        s,
                        &label,
                        font(12.5, false),
                        left + 14.0,
                        y,
                        width - 14.0,
                        height,
                        INK,
                    );
                }
                Part::Line => {
                    let rule = area(left * s, (y + height / 2.0) * s, width * s, s.max(1.0));
                    draw::fill(map, &draw::balloon(rule, 0.0, None), LINE, 1.0);
                }
                Part::Item { label, checked, .. } => {
                    if hover == Some(index) {
                        let row = scaled(&self.hits[index].0);
                        draw::fill(map, &draw::balloon(row, 9.0 * s, None), HOVER, 1.0);
                    }
                    text_line(
                        map,
                        text,
                        s,
                        label,
                        font(13.5, false),
                        left,
                        y,
                        width - 24.0,
                        height,
                        INK,
                    );
                    if *checked == Some(true) {
                        let x = EDGE + WIDTH - PAD - 13.0;
                        let mark = draw::check(x * s, (y + 9.0) * s, 11.0 * s);
                        draw::stroke(map, &mark, ACCENT, 2.4 * s);
                    }
                    index += 1;
                }
                Part::Chips { label, chips } => {
                    text_line(
                        map,
                        text,
                        s,
                        label,
                        font(13.5, false),
                        left,
                        y,
                        width * 0.4,
                        height,
                        INK,
                    );
                    for (label, _) in chips {
                        let rect = self.hits[index].0;
                        let hovered = hover == Some(index);
                        let pill = draw::balloon(scaled(&rect), 9.0 * s, None);
                        draw::fill(map, &pill, if hovered { ACCENT } else { HOVER }, 1.0);
                        let color = if hovered { PAPER } else { INK };
                        let f = font(11.5, true);
                        let mut buffer = text.layout(label, f, rect.width() * s, 1);
                        let (w, h) = extent(&buffer);
                        let x = rect.left() * s + (rect.width() * s - w) / 2.0;
                        let y = rect.top() * s + (rect.height() * s - h) / 2.0;
                        text.draw(map, &mut buffer, x, y, color);
                        index += 1;
                    }
                }
            }
            y += height;
        }
    }
}

/// Draws one line of text, vertically centred, with positions in logical
/// pixels.
#[allow(clippy::too_many_arguments)]
fn text_line(
    map: &mut Pixmap,
    text: &mut Text,
    scale: f32,
    label: &str,
    font: Font,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: u32,
) {
    let mut buffer = text.layout(label, font, width * scale, 1);
    let (_, text_height) = extent(&buffer);
    let top = y * scale + (height * scale - text_height) / 2.0;
    text.draw(map, &mut buffer, x * scale, top, color);
}

fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_xywh(x, y, w, h).expect("menu areas have a positive size")
}

impl Menu {
    pub fn new(popup: Popup, surface: Surface, layout: Layout) -> Self {
        Self { popup, surface, layout, hover: None }
    }

    /// Updates the highlighted item. Returns true if it changed.
    pub fn hover(&mut self, position: Option<(f64, f64)>) -> bool {
        let hover = position.and_then(|(x, y)| self.layout.hit(x, y));
        let changed = hover != self.hover;
        self.hover = hover;
        changed
    }

    pub fn action_at(&self, (x, y): (f64, f64)) -> Option<Action> {
        self.layout.hit(x, y).map(|i| self.layout.hits[i].1.clone())
    }

    pub fn draw(&self, text: &mut Text) -> Pixmap {
        let mut map = self.surface.blank();
        self.layout.draw(&mut map, self.surface.scale as f32, text, self.hover);
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(installer: bool, reminders: bool) -> Content {
        Content {
            pet: "Pip".into(),
            greeting: "Hi".into(),
            sessions: Vec::new(),
            installer,
            reminders,
            wander: true,
            emotions: None,
        }
    }

    #[test]
    fn disabled_features_are_not_offered() {
        let has = |l: &Layout, a: Action| l.hits.iter().any(|(_, x)| *x == a);
        let all = Layout::new(content(true, true));
        assert!(has(&all, Action::Settings("get")) && has(&all, Action::RemindIn(5)));
        let none = Layout::new(content(false, false));
        assert!(!has(&none, Action::Settings("get")) && !has(&none, Action::RemindIn(5)));
        assert!(has(&none, Action::Settings("general")) && has(&none, Action::Quit));
    }

    #[test]
    fn pet_management_actions_are_only_on_left_click() {
        let left = Layout::new(content(true, true));
        let right = Layout::new(Content {
            emotions: Some(vec![Emotion::Happiness]),
            ..content(true, true)
        });
        for action in [Action::Settings("pets"), Action::Settings("get"), Action::ToggleWander] {
            assert!(left.hits.iter().any(|(_, item)| *item == action));
            assert!(!right.hits.iter().any(|(_, item)| *item == action));
        }
        assert!(right.hits.iter().any(|(_, item)| *item == Action::Settings("general")));
    }

    #[test]
    fn clickable_areas_are_inside_and_do_not_overlap() {
        let layout = Layout::new(Content {
            emotions: Some(vec![Emotion::Happiness, Emotion::Surprise]),
            ..content(true, true)
        });
        assert!(layout.hits.iter().any(|(_, a)| *a == Action::Emote(Emotion::Happiness)));
        assert!(!layout.hits.iter().any(|(_, a)| *a == Action::Emote(Emotion::Disgust)));
        for (i, (a, _)) in layout.hits.iter().enumerate() {
            assert!(a.right() <= layout.size.0 as f32 && a.bottom() <= layout.size.1 as f32);
            let centre = ((a.left() + a.right()) / 2.0, (a.top() + a.bottom()) / 2.0);
            assert_eq!(layout.hit(centre.0.into(), centre.1.into()), Some(i));
        }
    }
}
