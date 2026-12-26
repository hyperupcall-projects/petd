//! Reactions to compositor events.

use smithay_client_toolkit::{
    compositor::CompositorHandler,
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::protocols::wp::{
        cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
        relative_pointer::zv1::client::zwp_relative_pointer_v1::ZwpRelativePointerV1,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{BTN_LEFT, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler},
        relative_pointer::{RelativeMotionEvent, RelativePointerHandler},
    },
    shell::{
        wlr_layer::{LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        xdg::{
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler},
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    protocol::{
        wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};

use super::App;

pub struct Pointer {
    pub seat: WlSeat,
    pointer: WlPointer,
    shape: Option<WpCursorShapeDeviceV1>,
    relative: Option<ZwpRelativePointerV1>,
}

impl Drop for Pointer {
    fn drop(&mut self) {
        if let Some(shape) = &self.shape {
            shape.destroy();
        }
        if let Some(relative) = &self.relative {
            relative.destroy();
        }
        if self.pointer.version() >= 3 {
            self.pointer.release();
        }
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The screen went away. Move to another one; if there is none, a new
        // screen will bring the pet back.
        let ours = |l: Option<&LayerSurface>| l == Some(layer);
        if ours(self.pet.as_ref().map(|p| &p.layer)) || ours(self.probe.as_ref()) {
            let gone = self.output.take();
            let other = self.outputs.outputs().find(|o| Some(o) != gone.as_ref());
            self.place_on_output(other);
        } else if ours(self.bubble.as_ref().map(|b| &b.layer)) {
            self.bubble = None;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if self.probe.as_ref() == Some(layer) {
            self.free_area_changed(configure.new_size);
        } else if let Some(pet) = self.pet.as_mut().filter(|p| &p.layer == layer) {
            pet.surface.configured = true;
            self.dirty = true;
        } else if let Some(bubble) = self.bubble.as_mut().filter(|b| &b.layer == layer)
            && !bubble.surface.configured
        {
            bubble.surface.configured = true;
            self.draw_bubble();
        }
    }
}

impl PopupHandler for App {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        _: PopupConfigure,
    ) {
        if let Some(menu) = self.menu.as_mut().filter(|m| &m.popup == popup) {
            menu.surface.configured = true;
            self.draw_menu();
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.menu.as_ref().is_some_and(|m| &m.popup == popup) {
            self.menu = None;
        }
    }
}

/// Popups come from the same protocol as windows, but petd has no windows.
impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {}

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        _: WindowConfigure,
        _: u32,
    ) {
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            self.pointer_event(pointer, event);
        }
    }
}

impl App {
    fn pointer_event(&mut self, pointer: &WlPointer, event: &PointerEvent) {
        use PointerEventKind::{Enter, Leave, Motion, Press, Release};

        if let Enter { serial } = event.kind {
            let device = self.pointers.iter().find(|p| &p.pointer == pointer);
            if let Some(shape) = device.and_then(|p| p.shape.as_ref()) {
                shape.set_shape(serial, Shape::Pointer);
            }
        }

        let on = |surface: Option<&WlSurface>| surface == Some(&event.surface);
        if on(self.menu.as_ref().map(|m| m.surface.wl())) {
            let menu = self.menu.as_mut().expect("checked above");
            match event.kind {
                Enter { .. } | Motion { .. } | Leave { .. } => {
                    let inside = !matches!(event.kind, Leave { .. });
                    if menu.hover(inside.then_some(event.position)) {
                        self.draw_menu();
                    }
                }
                Release { button: BTN_LEFT, .. } => {
                    if let Some(action) = menu.action_at(event.position) {
                        self.act(action);
                    }
                }
                _ => {}
            }
        } else if on(self.bubble.as_ref().map(|b| b.surface.wl())) {
            if let Press { button: BTN_LEFT | BTN_RIGHT, .. } = event.kind {
                self.click_bubble();
            }
        } else if on(self.pet.as_ref().map(|p| p.surface.wl())) {
            match event.kind {
                Press { button: BTN_LEFT, serial, .. } => self.press_pet(serial, event.position),
                Release { button: BTN_LEFT, .. } => self.release_pet(),
                Press { button: BTN_RIGHT, serial, .. } => {
                    self.menu = None;
                    let sessions = self.sessions.summaries();
                    self.open_menu(serial, sessions, true);
                }
                _ => {}
            }
        }
    }
}

impl RelativePointerHandler for App {
    fn relative_pointer_motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpRelativePointerV1,
        _: &WlPointer,
        event: RelativeMotionEvent,
    ) {
        // Positions relative to the pet would feed back as the pet moves;
        // relative motion does not have that problem.
        self.drag(event.delta);
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::Escape {
            self.menu = None;
        }
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer if !self.pointers.iter().any(|p| p.seat == seat) => {
                let Ok(pointer) = self.seats.get_pointer(qh, &seat) else { return };
                self.pointers.push(Pointer {
                    shape: self.cursor_shapes.as_ref().map(|m| m.get_shape_device(&pointer, qh)),
                    relative: self.relative_pointers.get_relative_pointer(&pointer, qh).ok(),
                    pointer,
                    seat,
                });
            }
            Capability::Keyboard if !self.keyboards.iter().any(|(s, _)| *s == seat) => {
                if let Ok(keyboard) = self.seats.get_keyboard(qh, &seat, None) {
                    self.keyboards.push((seat, keyboard));
                }
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer => {
                self.pointers.retain(|p| p.seat != seat);
                // The button will never be released, so drop the pet here.
                if self.dragging() {
                    self.release_pet();
                }
                self.press = None;
            }
            Capability::Keyboard => self.keyboards.retain(|(s, _)| *s != seat),
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.pointers.retain(|p| p.seat != seat);
        self.keyboards.retain(|(s, _)| *s != seat);
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        // Return to the favourite screen when it is plugged back in.
        let homesick = self.preferred_output().as_ref() == Some(&output)
            && self.output.as_ref() != Some(&output);
        if self.visible && (self.probe.is_none() || homesick) {
            self.place_on_output(homesick.then_some(output));
        }
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if self.output.as_ref() == Some(&output) {
            let other = self.outputs.outputs().find(|o| *o != output);
            self.place_on_output(other);
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
        // Handled more precisely through wp_fractional_scale_v1.
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        output: &wl_output::WlOutput,
    ) {
        // When the compositor picked the screen, find out which one it was.
        if self.output.is_none() && self.pet.as_ref().is_some_and(|p| p.surface.wl() == surface) {
            self.output = Some(output.clone());
        }
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
