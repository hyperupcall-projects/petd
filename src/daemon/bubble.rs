//! Speech bubbles.

use std::time::Instant;

use smithay_client_toolkit::shell::wlr_layer::LayerSurface;
use tiny_skia::{Pixmap, Rect};

use super::{
    draw::{self, INK, MUTED, PAPER},
    surface::Surface,
    text::{Font, Text, extent},
};

const MAX_TEXT_WIDTH: f32 = 230.0;
const PAD_X: f32 = 14.0;
const PAD_Y: f32 = 9.0;
const EDGE: f32 = 3.0;
pub const TAIL: f32 = 9.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub title: String,
    pub body: String,
    /// When to disappear; `None` means when dismissed.
    pub until: Option<Instant>,
    /// Identifies the session it is about, so that it can be withdrawn.
    pub key: Option<String>,
}

/// The bubble currently on screen.
pub struct Bubble {
    pub layer: LayerSurface,
    pub surface: Surface,
    pub message: Message,
    /// Tail position from the left, and whether it points down at the pet.
    pub tail: (f32, bool),
}

fn fonts(scale: f32) -> (Font, Font) {
    (Font { size: 14.0 * scale, bold: true }, Font { size: 12.5 * scale, bold: false })
}

/// Logical size of the bubble for a message, including the tail.
pub fn measure(message: &Message, scale: f32, text: &mut Text) -> (u32, u32) {
    let (title, body) = fonts(scale);
    let width = MAX_TEXT_WIDTH * scale;
    let (mut w, mut h) = extent(&text.layout(&message.title, title, width, 4));
    if !message.body.is_empty() {
        let (bw, bh) = extent(&text.layout(&message.body, body, width, 3));
        (w, h) = (w.max(bw), h + bh);
    }
    let width = (w / scale + 2.0 * (PAD_X + EDGE)).max(56.0);
    let height = h / scale + 2.0 * (PAD_Y + EDGE) + TAIL;
    (width.ceil() as u32 + 1, height.ceil() as u32)
}

impl Bubble {
    pub fn draw(&self, text: &mut Text) -> Pixmap {
        let mut map = self.surface.blank();
        let s = self.surface.scale as f32;
        let (x, down) = self.tail;
        let top = if down { EDGE } else { EDGE + TAIL } * s;
        let (width, height) = (map.width() as f32, map.height() as f32);
        let card = Rect::from_xywh(
            EDGE * s,
            top,
            width - 2.0 * EDGE * s,
            height - (2.0 * EDGE + TAIL) * s,
        )
        .expect("a bubble has a positive size");
        let shape = draw::balloon(card, 14.0 * s, Some((x * s, (TAIL - 2.0) * s, down)));
        draw::stroke(&mut map, &shape, INK, 4.0 * s);
        draw::fill(&mut map, &shape, PAPER, 1.0);

        let (title, body) = fonts(s);
        let left = (EDGE + PAD_X) * s;
        let mut y = top + PAD_Y * s;
        let mut buffer = text.layout(&self.message.title, title, MAX_TEXT_WIDTH * s, 4);
        text.draw(&mut map, &mut buffer, left, y, INK);
        y += extent(&buffer).1;
        if !self.message.body.is_empty() {
            let mut buffer = text.layout(&self.message.body, body, MAX_TEXT_WIDTH * s, 3);
            text.draw(&mut map, &mut buffer, left, y, MUTED);
        }
        map
    }
}
