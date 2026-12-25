//! Small building blocks for the settings pages.

use eframe::egui::{self, Color32, CornerRadius, Response, RichText, Sense, Ui, Vec2, WidgetText};
use image::RgbaImage;

pub const ACCENT: Color32 = Color32::from_rgb(0x6c, 0x5c, 0xe7);
pub const SWITCH_SIZE: Vec2 = Vec2::new(38.0, 21.0);

pub fn set_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        // The default text colours are hard to read at small sizes.
        let text = if style.visuals.dark_mode { 200 } else { 50 };
        style.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(text);
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.selection.stroke.color = Color32::WHITE;
        for font in style.text_styles.values_mut() {
            font.size *= 1.12;
        }
    });
}

pub fn texture(ctx: &egui::Context, name: &str, image: &RgbaImage) -> egui::TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR)
}

pub fn tab(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let size = Vec2::new(ui.available_width(), 32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let visuals = ui.visuals();
    let (fill, text) = if selected {
        (ACCENT, Color32::WHITE)
    } else if response.hovered() {
        (visuals.widgets.hovered.weak_bg_fill, visuals.strong_text_color())
    } else {
        (Color32::TRANSPARENT, visuals.text_color())
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let at = rect.left_center() + Vec2::new(12.0, 0.0);
    ui.painter().text(at, egui::Align2::LEFT_CENTER, label, font, text);
    response
}

/// A titled group of settings.
pub fn card(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).strong().size(16.0));
    boxed(ui, contents);
    ui.add_space(8.0);
}

pub fn boxed(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::group(ui.style()).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui);
    });
}

pub fn notice(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let fill = ui.visuals().faint_bg_color;
    egui::Frame::group(ui.style()).corner_radius(10).fill(fill).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(contents);
    });
}

/// A label with an optional explanation on the left and a control on the right.
pub fn row<R>(ui: &mut Ui, label: &str, hint: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 210.0).max(160.0);
        ui.allocate_ui(Vec2::new(width, 0.0), |ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(label);
                if !hint.is_empty() {
                    ui.label(weak(hint));
                }
            });
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control).inner
    })
    .inner
}

pub fn weak(text: &str) -> RichText {
    RichText::new(text).size(12.0)
}

/// A row with an on/off switch. Returns true if it was just flipped.
pub fn switch_row(ui: &mut Ui, label: &str, hint: &str, on: &mut bool) -> bool {
    row(ui, label, hint, |ui| switch(ui, label, on))
}

pub fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let (rect, mut response) = ui.allocate_exact_size(SWITCH_SIZE, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let off = ui.visuals().widgets.inactive.bg_fill;
    let fill = off.lerp_to_gamma(ACCENT, t);
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(rect, CornerRadius::same(radius as u8), fill);
    let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), radius - 3.0, Color32::WHITE);
    response.changed()
}

pub fn wrapped(ui: &mut Ui, text: impl Into<WidgetText>) {
    ui.add(egui::Label::new(text).wrap());
}
