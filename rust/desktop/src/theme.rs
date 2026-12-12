use crate::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Margin, Response, RichText, Stroke, TextStyle, Ui, Vec2,
};
use std::{borrow::Cow, sync::Arc};

pub(crate) const PAPER: Color32 = Color32::from_rgb(236, 240, 245);
pub(crate) const PANEL: Color32 = Color32::from_rgb(255, 255, 255);
pub(crate) const INK: Color32 = Color32::from_rgb(26, 39, 56);
pub(crate) const MUTED: Color32 = Color32::from_rgb(75, 93, 114);
pub(crate) const ACCENT: Color32 = Color32::from_rgb(16, 86, 165);
pub(crate) const AMBER: Color32 = Color32::from_rgb(151, 73, 17);
pub(crate) const LINE: Color32 = Color32::from_rgb(190, 201, 216);
pub(crate) const SOFT: Color32 = Color32::from_rgb(226, 238, 253);
pub(crate) const ERROR: Color32 = Color32::from_rgb(169, 43, 41);
pub(crate) const DEEP: Color32 = Color32::from_rgb(18, 58, 112);
const HOVER: Color32 = Color32::from_rgb(14, 102, 194);

fn display_family() -> FontFamily {
    FontFamily::Name(Arc::from("workbench-display"))
}

pub(crate) fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    const BODY_FONT: &[u8] = include_bytes!("../assets/WorkbenchSans.otf");
    const DISPLAY_FONT: &[u8] = include_bytes!("../assets/WorkbenchSans-Bold.otf");
    let body = "workbench-sans".to_owned();
    let display = "workbench-bold".to_owned();
    fonts
        .font_data
        .insert(body.clone(), Arc::new(FontData::from_static(BODY_FONT)));
    fonts.font_data.insert(
        display.clone(),
        Arc::new(FontData::from_static(DISPLAY_FONT)),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, body.clone());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(body.clone());
    fonts.families.insert(display_family(), vec![display, body]);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.override_text_color = Some(INK);
    style.visuals.weak_text_color = Some(MUTED);
    style.visuals.panel_fill = PAPER;
    style.visuals.window_fill = PANEL;
    style.visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    style.visuals.window_corner_radius = CornerRadius::same(4);
    style.visuals.menu_corner_radius = CornerRadius::same(3);
    style.visuals.faint_bg_color = Color32::from_rgb(243, 246, 249);
    style.visuals.extreme_bg_color = Color32::WHITE;
    style.visuals.code_bg_color = SOFT;
    style.visuals.selection.bg_fill = Color32::from_rgb(186, 216, 251);
    style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.warn_fg_color = AMBER;
    style.visuals.error_fg_color = ERROR;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, MUTED);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    style.visuals.widgets.noninteractive.bg_fill = PAPER;
    style.visuals.widgets.inactive.bg_fill = PANEL;
    style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(248, 250, 253);
    style.visuals.widgets.inactive.bg_stroke =
        Stroke::new(1.0_f32, Color32::from_rgb(167, 181, 198));
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
    style.visuals.widgets.hovered.bg_fill = SOFT;
    style.visuals.widgets.hovered.weak_bg_fill = SOFT;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.active = style.visuals.widgets.hovered;
    style.visuals.widgets.open = style.visuals.widgets.hovered;
    style.interaction.selectable_labels = false;
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    for widget in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(3);
        widget.expansion = 0.0;
    }
    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style.spacing.button_padding = Vec2::new(7.0, 3.0);
    style.spacing.interact_size = Vec2::new(38.0, 23.0);
    style.spacing.combo_width = 176.0;
    style.spacing.window_margin = Margin::same(14);
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(13.0));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(18.0, display_family()));
    ctx.set_style(style);
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
}

#[must_use]
pub(crate) fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, display_family()))
}

#[must_use]
pub(crate) fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace()
}

#[must_use]
pub(crate) fn preview(text: &str, limit: usize) -> Cow<'_, str> {
    match text.char_indices().nth(limit) {
        Some((offset, _)) => Cow::Owned(format!("{}…", &text[..offset])),
        None => Cow::Borrowed(text),
    }
}

#[must_use]
pub(crate) fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

pub(crate) fn section(ui: &mut Ui, text: &str) -> Response {
    ui.label(heading(text, 14.0))
}

pub(crate) fn card() -> Frame {
    Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, LINE))
        .inner_margin(Margin::same(7))
        .corner_radius(CornerRadius::same(2))
}

pub(crate) fn primary(ui: &mut Ui, text: &str) -> Response {
    primary_size(ui, text, Vec2::new(0.0, 24.0))
}

pub(crate) fn primary_size(ui: &mut Ui, text: &str, size: Vec2) -> Response {
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        for (view, color) in [
            (&mut widgets.inactive, ACCENT),
            (&mut widgets.hovered, HOVER),
            (&mut widgets.active, DEEP),
        ] {
            view.bg_fill = color;
            view.weak_bg_fill = color;
            view.bg_stroke = Stroke::new(1.0_f32, color);
        }
        ui.add(egui::Button::new(heading(text, 13.0).color(Color32::WHITE)).min_size(size))
    })
    .inner
}

pub(crate) fn quiet(ui: &mut Ui, text: &str) -> Response {
    ui.button(text)
}

pub(crate) fn format_count(value: usize) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }
        formatted.push(digit);
    }
    formatted
}

pub(crate) fn format_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}
