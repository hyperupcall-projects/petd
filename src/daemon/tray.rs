//! The system tray icon.

use image::RgbaImage;
use ksni::{
    Icon, MenuItem, ToolTip,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, StandardItem},
};

use super::menu::Action;

/// The parts of the tray that change while petd runs.
#[derive(Clone, PartialEq)]
pub struct State {
    pub pet: String,
    pub status: String,
    pub needs_attention: bool,
    pub visible: bool,
    pub wander: bool,
    pub installer: bool,
}

struct PetTray {
    state: State,
    icon: Icon,
    send: Box<dyn Fn(Action) + Send>,
}

pub struct Tray {
    handle: Handle<PetTray>,
    last: State,
}

fn to_icon(image: &RgbaImage) -> Icon {
    Icon {
        width: image.width() as i32,
        height: image.height() as i32,
        // RGBA to ARGB.
        data: image.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect(),
    }
}

impl Tray {
    pub fn start(
        state: State,
        icon: &RgbaImage,
        send: impl Fn(Action) + Send + 'static,
    ) -> anyhow::Result<Self> {
        let tray = PetTray { state: state.clone(), icon: to_icon(icon), send: Box::new(send) };
        // At login the panel may start after petd, so do not insist that a
        // tray is there already.
        let handle = tray.assume_sni_available(true).spawn()?;
        Ok(Self { handle, last: state })
    }

    pub fn update(&mut self, state: State) {
        if state != self.last {
            self.last = state.clone();
            self.handle.update(|tray| tray.state = state);
        }
    }

    pub fn set_icon(&self, icon: &RgbaImage) {
        self.handle.update(|tray| tray.icon = to_icon(icon));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.handle.shutdown();
    }
}

fn item(label: &str, icon: &str, action: Action) -> MenuItem<PetTray> {
    StandardItem {
        label: label.into(),
        icon_name: icon.into(),
        activate: Box::new(move |tray: &mut PetTray, _| (tray.send)(action.clone())),
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for PetTray {
    fn id(&self) -> String {
        "petd".into()
    }

    fn title(&self) -> String {
        self.state.pet.clone()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![self.icon.clone()]
    }

    fn attention_icon_pixmap(&self) -> Vec<Icon> {
        vec![self.icon.clone()]
    }

    fn status(&self) -> ksni::Status {
        if self.state.needs_attention { ksni::Status::NeedsAttention } else { ksni::Status::Active }
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.state.pet.clone(),
            description: self.state.status.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        (self.send)(if self.state.visible { Action::Hide } else { Action::Show });
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![
            if self.state.visible {
                item("Hide pet", "view-hidden", Action::Hide)
            } else {
                item("Show pet", "view-visible", Action::Show)
            },
            CheckmarkItem {
                label: "Wander around".into(),
                checked: self.state.wander,
                activate: Box::new(|tray: &mut Self, _| (tray.send)(Action::ToggleWander)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            item("Change pet…", "preferences-desktop-theme", Action::Settings("pets")),
        ];
        if self.state.installer {
            menu.push(item("Get new pets…", "get-hot-new-stuff", Action::Settings("get")));
        }
        menu.extend([
            item("Settings…", "configure", Action::Settings("general")),
            MenuItem::Separator,
            item("Quit", "application-exit", Action::Quit),
        ]);
        menu
    }
}
