//! Follows the desktop's light or dark mode. On Wayland the windowing library
//! does not know it, so ask the settings portal.

use std::{
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};

use eframe::egui::{self, Theme};
use futures_util::StreamExt;
use zbus::{Connection, OwnedVariant, Proxy};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// Keeps the theme that "System" stands for up to date from a thread.
pub fn follow_system(ctx: &egui::Context) {
    let (ready, first) = mpsc::channel();
    let ctx = ctx.clone();
    thread::spawn(move || {
        if let Err(e) = zbus::block_on(watch(&ctx, &ready)) {
            eprintln!("petd: cannot follow the desktop's light or dark mode: {e}");
        }
    });
    // Usually takes a few milliseconds, and avoids a flash of the wrong theme.
    let _ = first.recv_timeout(Duration::from_millis(200));
}

async fn watch(ctx: &egui::Context, ready: &Sender<()>) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let portal = Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    // Subscribe first, so that no change is missed in between.
    let mut changes =
        portal.receive_signal_with_args("SettingChanged", &[(0, NAMESPACE), (1, KEY)]).await?;
    loop {
        let value: OwnedVariant = portal.call("ReadOne", &(NAMESPACE, KEY)).await?;
        let theme = theme(u32::try_from(value).unwrap_or_default());
        ctx.options_mut(|options| options.fallback_theme = theme);
        ctx.request_repaint();
        let _ = ready.send(());
        if changes.next().await.is_none() {
            return Ok(());
        }
    }
}

/// 1 means dark, 2 means light, and anything else that there is no preference.
fn theme(color_scheme: u32) -> Theme {
    if color_scheme == 1 { Theme::Dark } else { Theme::Light }
}
