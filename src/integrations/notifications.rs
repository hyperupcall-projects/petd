//! Desktop notifications over the freedesktop D-Bus interface.

use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use anyhow::Result;
use zbus::{Connection, Variant};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

pub struct Notification {
    /// A later notification with the same key replaces this one.
    pub key: String,
    pub title: String,
    pub body: String,
    /// An icon name or the path of an image.
    pub icon: String,
    /// Stay on screen until dismissed.
    pub sticky: bool,
    /// A name from the freedesktop sound theme.
    pub sound: Option<&'static str>,
}

enum Message {
    Show(Notification),
    Close(String),
}

/// Sends notifications from its own thread, so a slow notification service
/// cannot freeze the pet.
pub struct Notifier(Sender<Message>);

impl Notifier {
    pub fn start() -> Self {
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("notifications".into())
            .spawn(move || run(&receiver))
            .expect("can start a thread");
        Self(sender)
    }

    pub fn show(&self, notification: Notification) {
        let _ = self.0.send(Message::Show(notification));
    }

    /// Withdraws a notification that no longer applies.
    pub fn close(&self, key: &str) {
        let _ = self.0.send(Message::Close(key.to_owned()));
    }
}

fn run(receiver: &Receiver<Message>) {
    let mut bus = None;
    let mut shown: HashMap<String, u32> = HashMap::new();
    for message in receiver {
        if let Err(e) = zbus::block_on(handle(&mut bus, &mut shown, message)) {
            eprintln!("petd: notification failed: {e:#}");
            // Reconnect next time.
            bus = None;
        }
    }
}

async fn handle(
    bus: &mut Option<Connection>,
    shown: &mut HashMap<String, u32>,
    message: Message,
) -> Result<()> {
    if bus.is_none() {
        *bus = Some(Connection::session().await?);
    }
    let bus = bus.as_ref().expect("connected above");
    match message {
        Message::Show(n) => {
            let mut hints: HashMap<&str, Variant> = HashMap::new();
            hints.insert("urgency", Variant::U8(1));
            match n.sound {
                Some(sound) => hints.insert("sound-name", sound.into()),
                None => hints.insert("suppress-sound", true.into()),
            };
            let replaces = shown.get(&n.key).copied().unwrap_or(0);
            let timeout: i32 = if n.sticky { 0 } else { -1 };
            let reply = bus
                .call_method(
                    Some(SERVICE),
                    PATH,
                    Some(SERVICE),
                    "Notify",
                    &(
                        "petd",
                        replaces,
                        n.icon.as_str(),
                        n.title.as_str(),
                        escape(&n.body),
                        Vec::<&str>::new(),
                        &hints,
                        timeout,
                    ),
                )
                .await?;
            shown.insert(n.key, reply.body().deserialize()?);
        }
        Message::Close(key) => {
            if let Some(id) = shown.remove(&key) {
                // It may have been dismissed already.
                let _ = bus
                    .call_method(Some(SERVICE), PATH, Some(SERVICE), "CloseNotification", &(id,))
                    .await;
            }
        }
    }
    Ok(())
}

/// Notification bodies may contain markup, and project names are untrusted.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}
