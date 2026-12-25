//! A Wayland surface that is drawn at the exact pixel density of its screen.

use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    shm::slot::{Buffer, SlotPool},
};
use tiny_skia::Pixmap;
use wayland_client::{
    Connection, QueueHandle,
    globals::{BindError, GlobalList},
    protocol::{wl_shm, wl_surface::WlSurface},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::{self, WpFractionalScaleManagerV1},
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{
        wp_viewport::{self, WpViewport},
        wp_viewporter::{self, WpViewporter},
    },
};

use super::App;

/// Frames that may be waiting for the compositor before we skip drawing.
const MAX_BUFFERS: usize = 4;

/// The globals needed for crisp output at any scale.
pub struct Scaling {
    viewporter: WpViewporter,
    fractional: Option<WpFractionalScaleManagerV1>,
}

impl Scaling {
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<App>) -> Result<Self, BindError> {
        Ok(Self {
            viewporter: globals.bind(qh, 1..=1, ScaleData(None))?,
            fractional: globals.bind(qh, 1..=1, ScaleData(None)).ok(),
        })
    }
}

/// User data for the scaling protocols. Only `wp_fractional_scale_v1` has
/// events, and it needs to know which surface it belongs to.
pub struct ScaleData(Option<WlSurface>);

pub struct Surface {
    wl: WlSurface,
    viewport: WpViewport,
    fractional: Option<WpFractionalScaleV1>,
    /// Logical size.
    pub size: (u32, u32),
    pub scale: f64,
    /// Drawing before the first configure is a protocol error.
    pub configured: bool,
    buffers: Vec<(Buffer, (u32, u32))>,
}

impl Surface {
    /// `scale` is a guess that is used until the compositor tells us better.
    pub fn new(
        wl: WlSurface,
        size: (u32, u32),
        scale: f64,
        scaling: &Scaling,
        qh: &QueueHandle<App>,
    ) -> Self {
        let viewport = scaling.viewporter.get_viewport(&wl, qh, ScaleData(None));
        let fractional = scaling
            .fractional
            .as_ref()
            .map(|m| m.get_fractional_scale(&wl, qh, ScaleData(Some(wl.clone()))));
        Self { wl, viewport, fractional, size, scale, configured: false, buffers: Vec::new() }
    }

    pub fn wl(&self) -> &WlSurface {
        &self.wl
    }

    pub fn blank(&self) -> Pixmap {
        let pixels = |logical: u32| ((f64::from(logical) * self.scale).round() as u32).max(1);
        Pixmap::new(pixels(self.size.0), pixels(self.size.1)).expect("size is not zero")
    }

    /// Shows a frame. Returns false if the compositor is still busy with the
    /// previous ones, for example because the screen is off.
    pub fn present(&mut self, pool: &mut SlotPool, map: &Pixmap) -> bool {
        let size = (map.width(), map.height());
        self.buffers.retain(|(_, s)| *s == size);
        let free = self.buffers.iter().position(|(buffer, _)| pool.canvas(buffer).is_some());
        let index = match free {
            Some(index) => index,
            None if self.buffers.len() >= MAX_BUFFERS => return false,
            None => {
                let (w, h) = (size.0 as i32, size.1 as i32);
                match pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) {
                    Ok((buffer, _)) => self.buffers.push((buffer, size)),
                    Err(e) => {
                        eprintln!("petd: cannot allocate a frame: {e}");
                        return false;
                    }
                }
                self.buffers.len() - 1
            }
        };
        let buffer = &self.buffers[index].0;
        let Some(canvas) = pool.canvas(buffer) else { return false };
        let pixels = map.data().as_chunks::<4>().0;
        for (out, pixel) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            *out = [pixel[2], pixel[1], pixel[0], pixel[3]];
        }
        self.viewport.set_destination(self.size.0 as i32, self.size.1 as i32);
        self.wl.damage_buffer(0, 0, i32::MAX, i32::MAX);
        if let Err(e) = buffer.attach_to(&self.wl) {
            eprintln!("petd: cannot attach a frame: {e}");
            return false;
        }
        self.wl.commit();
        true
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // The wl_surface itself is destroyed by its layer surface or popup.
        self.viewport.destroy();
        if let Some(fractional) = &self.fractional {
            fractional.destroy();
        }
    }
}

macro_rules! no_events {
    ($($proxy:ty => $event:ty),*) => {$(
        impl Dispatch2<$proxy, App> for ScaleData {
            fn event(
                &self, _: &mut App, _: &$proxy, _: $event, _: &Connection, _: &QueueHandle<App>,
            ) {
            }
        }
    )*};
}

no_events!(
    WpViewporter => wp_viewporter::Event,
    WpViewport => wp_viewport::Event,
    WpFractionalScaleManagerV1 => wp_fractional_scale_manager_v1::Event
);

impl Dispatch2<WpFractionalScaleV1, App> for ScaleData {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let (wp_fractional_scale_v1::Event::PreferredScale { scale }, Some(surface)) =
            (event, &self.0)
        {
            app.scale_changed(surface, f64::from(scale) / 120.0);
        }
    }
}
