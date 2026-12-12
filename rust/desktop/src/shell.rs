//! Native single-window workspace. The shell only places views, routes commands,
//! and hosts common dialogs. Feature modules own their documents and editors.
mod commands;
mod dialogs;
mod icons;
mod menu;
mod toolbar;

pub(crate) use icons::app_icon;

use crate::{
    Studio, Tab, egui,
    settings::{MAX_ZOOM, MIN_ZOOM, Settings},
    theme,
};
use egui::{
    Align, CentralPanel, Context, CursorIcon, Frame, Layout, Margin, Rect, Sense, Stroke,
    TopBottomPanel, Ui, UiBuilder, pos2,
};

// Respect the operating system's display scale. At the smallest zoom,
// a 690 × 480 logical-pixel window still has 920 × 640 points for controls.
const WORKBENCH: egui::Vec2 = egui::vec2(920., 640.);

pub(super) fn minimum_window_size() -> egui::Vec2 {
    WORKBENCH * (f32::from(MIN_ZOOM) / 100.)
}

fn zoom_limit(logical: egui::Vec2) -> f32 {
    (logical.x / WORKBENCH.x)
        .min(logical.y / WORKBENCH.y)
        .clamp(f32::from(MIN_ZOOM) / 100., f32::from(MAX_ZOOM) / 100.)
}

#[derive(Default)]
pub(super) struct Shell {
    preferences: Option<Settings>,
    help: Option<PopupPage>,
    new_image: Option<NewImage>,
    title: String,
    menu_focus: Option<egui::Key>,
}

#[derive(Clone, Copy)]
enum PopupPage {
    Shortcuts,
    About,
}

struct NewImage {
    base: String,
    size: String,
    fill: String,
    error: Option<String>,
}

impl Shell {
    pub(super) fn modal_open(&self) -> bool {
        self.preferences.is_some() || self.help.is_some() || self.new_image.is_some()
    }
}

impl Studio {
    pub(super) fn workspace_ui(&mut self, ctx: &Context) {
        self.update_window(ctx);
        TopBottomPanel::top("menu")
            .frame(
                Frame::NONE
                    .fill(theme::PANEL)
                    .inner_margin(Margin::symmetric(5, 2)),
            )
            .show(ctx, |ui| self.menu_bar(ui, ctx));
        if self.settings.show_toolbar {
            TopBottomPanel::top("quick-actions")
                .frame(
                    Frame::NONE
                        .fill(theme::PAPER)
                        .inner_margin(Margin::symmetric(6, 3)),
                )
                .show(ctx, |ui| self.toolbar(ui));
        }
        TopBottomPanel::top("workspace-tabs")
            .frame(
                Frame::NONE
                    .fill(theme::PAPER)
                    .inner_margin(Margin::symmetric(6, 0)),
            )
            .show(ctx, |ui| self.tabs(ui));
        TopBottomPanel::bottom("status")
            .frame(
                Frame::NONE
                    .fill(theme::PANEL)
                    .inner_margin(Margin::symmetric(8, 1)),
            )
            .show(ctx, |ui| self.status_bar(ui));
        CentralPanel::default()
            .frame(Frame::NONE.fill(theme::PAPER).inner_margin(Margin::same(6)))
            .show(ctx, |ui| {
                if self.file_job.is_some() || self.shell_modal_open() {
                    ui.disable();
                }
                match self.tab {
                    Tab::Scan => self.scan_workspace(ui),
                    Tab::Table => self.table_view(ui),
                    Tab::Analysis => self.analysis_view(ui),
                    Tab::Debug => self.debugger_view(ui),
                    Tab::Extensions => self.extensions_view(ui),
                    Tab::Memory => self.memory_view(ui),
                    Tab::Pointers => self.pointers_view(ui),
                }
            });
    }

    fn update_window(&mut self, ctx: &Context) {
        // Preserve system DPI. Limit only the additional user zoom when
        // needed to keep controls and dialogs reachable on smaller screens.
        let zoom = ctx.zoom_factor();
        let logical = ctx.content_rect().size() * zoom;
        let requested = f32::from(self.settings.zoom_percent) / 100.;
        let effective = requested.min(zoom_limit(logical));
        if (effective - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(effective);
        }

        let title = format!(
            "Cheat Engine · Rust {}  —  {}{}",
            env!("CARGO_PKG_VERSION"),
            self.tab.label(),
            if self.snapshot_dirty()
                || self.table_dirty
                || self.has_unsaved_extensions()
                || self.has_unsaved_scans()
                || self.has_unsaved_pointers()
                || self.has_unsaved_debugger()
                || self.has_unsaved_structure()
            {
                " *"
            } else {
                ""
            }
        );
        if self.shell.title != title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.shell.title = title;
        }
    }

    fn scan_workspace(&mut self, ui: &mut Ui) {
        self.tutorial_banner(ui);
        let bounds = ui.available_rect_before_wrap();
        if !self.settings.show_dock || bounds.height() < MIN_SCAN_HEIGHT + MIN_DOCK_HEIGHT + DIVIDER
        {
            self.scanner_view(ui);
            return;
        }
        // Keep the user's preferred size on resize, even when a smaller
        // viewport temporarily forces the dock to be shorter.
        let dock_height = clamp_dock(self.settings.dock_height, bounds);
        let split = bounds.bottom() - dock_height;
        let divider = Rect::from_min_max(
            pos2(bounds.left(), split - DIVIDER),
            pos2(bounds.right(), split),
        );
        let response = ui
            .interact(
                divider,
                ui.id().with("address-divider"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeVertical)
            .on_hover_text("拖动调整地址表高度，双击恢复");
        if response.double_clicked() {
            self.settings.dock_height = Settings::default().dock_height;
        } else if response.dragged()
            && let Some(cursor) = response.interact_pointer_pos()
        {
            self.settings.dock_height =
                clamp_dock(bounds.bottom() - cursor.y - DIVIDER * 0.5, bounds);
        }
        let line = if response.hovered() || response.dragged() {
            theme::ACCENT
        } else {
            theme::LINE
        };
        let center = divider.center();
        ui.painter()
            .hline(divider.x_range(), center.y, Stroke::new(1_f32, line));
        ui.painter().hline(
            (center.x - 24.)..=(center.x + 24.),
            center.y,
            Stroke::new(3_f32, line),
        );
        let mut scan = bounds;
        scan.set_bottom(divider.top());
        let mut table = bounds;
        table.set_top(divider.bottom());
        self.scanner_view(&mut pane(ui, scan, "search"));
        self.table_dock(&mut pane(ui, table, "address-table"));
        ui.advance_cursor_after_rect(bounds);
    }
}

const MIN_DOCK_HEIGHT: f32 = 130.;
const MIN_SCAN_HEIGHT: f32 = 265.;
const DIVIDER: f32 = 8.;

fn clamp_dock(height: f32, bounds: Rect) -> f32 {
    height.clamp(
        MIN_DOCK_HEIGHT,
        (bounds.height() - MIN_SCAN_HEIGHT - DIVIDER).clamp(MIN_DOCK_HEIGHT, 980.),
    )
}

fn pane(ui: &mut Ui, rect: Rect, id: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

#[cfg(test)]
mod tests;
