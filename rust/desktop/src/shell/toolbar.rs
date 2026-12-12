//! Dense tool strip and tab row. Labels are painted with the same metrics as
//! standard egui controls, with explicit keyboard focus and accessible names.
use super::{commands::Command, icons::Icon};
use crate::{
    FileTask, Studio, Tab,
    documents::file_label,
    egui,
    theme::{self, ACCENT, AMBER, DEEP, ERROR, INK, LINE, MUTED, PANEL, SOFT},
};
use egui::{
    Align, Align2, Color32, FontId, Label, Layout, Response, RichText, Sense, Stroke, StrokeKind,
    Ui, WidgetInfo, WidgetType, pos2, vec2,
};

impl Studio {
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        use Command::*;
        use FileTask::*;
        ui.spacing_mut().item_spacing.x = 2.;
        ui.horizontal(|ui| {
            ui.set_height(28.);
            if self.live.is_some() {
                self.tool(ui, Icon::Disconnect, Disconnect, "断开");
            } else {
                self.tool(ui, Icon::Monitor, File(ConnectLive), "连接");
            }
            separator(ui);
            self.tool(ui, Icon::Open, File(OpenSnapshot), "打开");
            self.tool(ui, Icon::Save, File(SaveSnapshot), "另存");
            separator(ui);
            self.tool(ui, Icon::LoadTable, File(ImportTable), "导入表");
            self.tool(ui, Icon::SaveTable, File(ExportTable), "导出表");
            separator(ui);
            self.tool(ui, Icon::Undo, Undo, "");
            self.tool(ui, Icon::Redo, Redo, "");
            separator(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.tool(ui, Icon::Settings, Settings, "");
                self.tool(ui, Icon::Tutorial, Tutorial, "教程");
                separator(ui);
                self.source_label(ui);
            });
        });
    }

    fn tool(&mut self, ui: &mut Ui, icon: Icon, action: Command, label: &str) {
        let enabled = action.enabled(self);
        let selected = action.selected(self, ui.ctx());
        let shortcut = action.shortcut(self.tab);
        let name = action.label();
        let help = if shortcut.is_empty() {
            name.to_owned()
        } else {
            format!("{name}   {shortcut}")
        };
        let width = if label.is_empty() {
            29.
        } else {
            35. + label.chars().count() as f32 * 13.
        };
        let (rect, response) = ui.allocate_exact_size(
            vec2(width, 27.),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
        let painter = ui.painter();
        if enabled
            && (response.hovered()
                || response.has_focus()
                || response.is_pointer_button_down_on()
                || selected)
        {
            let border = if response.hovered() || response.has_focus() {
                ACCENT
            } else {
                LINE
            };
            let fill = if response.is_pointer_button_down_on() {
                Color32::from_rgb(197, 219, 248)
            } else {
                SOFT
            };
            painter.rect(
                rect,
                2,
                fill,
                Stroke::new(1_f32, border),
                StrokeKind::Inside,
            );
        }
        let center = pos2(rect.left() + 14.5, rect.center().y);
        icon.draw(painter, center);
        if !label.is_empty() {
            painter.text(
                pos2(rect.left() + 28., rect.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.),
                INK,
            );
        }
        if !enabled {
            painter.rect_filled(rect, 2, theme::PAPER.gamma_multiply(0.58));
        }
        if response.on_hover_text(help).clicked() && enabled {
            action.perform(self, ui.ctx());
        }
    }

    fn source_label(&self, ui: &mut Ui) {
        let (color, mode, title, detail) = if let Some(live) = &self.live {
            let (color, mode) = if !live.ready() {
                (ERROR, "已失联")
            } else if live.pending() {
                (AMBER, "等待回执")
            } else if live.read_only() {
                (MUTED, "只读协作")
            } else {
                (Color32::from_rgb(15, 126, 93), "协作写入")
            };
            (
                color,
                mode,
                file_label(live.name()),
                format!(
                    "{}\n第 {} 代，{} 个可写区间",
                    live.name().display(),
                    live.generation(),
                    live.write_ranges()
                ),
            )
        } else if self.tutorial.is_some() {
            (
                ACCENT,
                "教程",
                "练习快照".into(),
                "内置离线数据，按 Ctrl+T 返回练习。".into(),
            )
        } else if let Some(path) = &self.active_path {
            (
                ACCENT,
                "快照",
                file_label(path),
                path.to_string_lossy().into_owned(),
            )
        } else if self.snapshot().is_some() {
            let name = self
                .origin_label
                .clone()
                .unwrap_or_else(|| "未命名快照".into());
            (ACCENT, "快照", name.clone(), name)
        } else {
            (
                MUTED,
                "未选择数据源",
                "打开文件或启动教程".into(),
                "拖放本地快照、地址表或扫描会话。".into(),
            )
        };
        let dirty = if self.snapshot_dirty() { " *" } else { "" };
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, 24.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.;
                ui.add_space(4.);
                let (rect, _) = ui.allocate_exact_size(vec2(9., 12.), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4., color);
                ui.label(theme::heading(format!("{mode}{dirty}"), 13.).color(color));
                ui.add(
                    Label::new(RichText::new(theme::preview(&title, 180)).color(INK)).truncate(),
                )
                .on_hover_text(detail);
            },
        );
    }

    pub(super) fn tabs(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 1.;
        ui.horizontal(|ui| {
            ui.set_height(28.);
            let line_y = ui.max_rect().bottom() - 0.5;
            ui.painter()
                .hline(ui.max_rect().x_range(), line_y, Stroke::new(1_f32, LINE));
            for tab in Tab::ALL {
                let command = Command::Panel(tab);
                let selected = self.tab == tab;
                let dirty = match tab {
                    Tab::Table => self.table_dirty,
                    Tab::Extensions => self.has_unsaved_extensions(),
                    Tab::Debug => self.has_unsaved_debugger(),
                    Tab::Analysis => self.has_unsaved_structure(),
                    Tab::Pointers => self.has_unsaved_pointers(),
                    Tab::Scan => self.has_unsaved_scans() || self.snapshot_dirty(),
                    _ => false,
                };
                let enabled = command.enabled(self);
                let response = tab_button(ui, tab.label(), selected, dirty, enabled);
                if response
                    .on_hover_text(format!("{}    {}", tab.label(), tab.shortcut()))
                    .clicked()
                {
                    command.perform(self, ui.ctx());
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.tab == Tab::Scan {
                    self.tool(
                        ui,
                        Icon::Dock,
                        Command::ToggleDock,
                        if self.settings.show_dock {
                            "收起地址表"
                        } else {
                            "显示地址表"
                        },
                    );
                }
                if let Some(path) = &self.table_path
                    && ui.available_width() > 130.
                {
                    ui.add(Label::new(theme::muted(file_label(path)).small()).truncate())
                        .on_hover_text(path.to_string_lossy());
                }
            });
        });
    }

    pub(super) fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_height(23.);
            let color = if self.status.is_error { ERROR } else { DEEP };
            let (indicator, _) = ui.allocate_exact_size(vec2(10., 12.), Sense::hover());
            if self.file_job.is_some() || self.structure_job_running() {
                egui::Spinner::new()
                    .size(12.)
                    .color(ACCENT)
                    .paint_at(ui, indicator.expand(1.));
            } else {
                ui.painter().circle_filled(indicator.center(), 3.5, color);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.warnings.is_empty() {
                    let label = RichText::new(format!("导入提示 ({})", self.warnings.len()))
                        .color(AMBER)
                        .small();
                    if ui
                        .add_enabled(!self.modal_open(), egui::Button::new(label).frame(false))
                        .clicked()
                    {
                        self.show_warnings = true;
                    }
                    separator(ui);
                }
                if let Some(image) = self.snapshot() {
                    ui.label(
                        theme::mono(theme::format_size(image.len()))
                            .size(12.)
                            .color(MUTED),
                    );
                    if ui.available_width() > 420. {
                        separator(ui);
                        ui.label(
                            theme::mono(format!("{:08X} – {:08X}", image.base(), image.last()))
                                .size(12.)
                                .color(MUTED),
                        );
                    }
                    if let Some(live) = &self.live {
                        separator(ui);
                        ui.label(
                            theme::mono(format!("#{}", live.generation()))
                                .size(12.)
                                .color(MUTED),
                        );
                    }
                    separator(ui);
                } else {
                    ui.label(theme::muted("F1  快捷键").small());
                    separator(ui);
                }
                ui.allocate_ui_with_layout(
                    ui.available_size(),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            Label::new(RichText::new(&self.status.message).color(color).size(12.))
                                .truncate()
                                .sense(Sense::click()),
                        )
                        .on_hover_text(&self.status.message)
                        .context_menu(|ui| {
                            if ui.button("复制状态消息").clicked() {
                                ui.ctx().copy_text(self.status.message.clone());
                                ui.close();
                            }
                        });
                    },
                );
            });
        });
    }
}

fn tab_button(ui: &mut Ui, name: &str, selected: bool, dirty: bool, enabled: bool) -> Response {
    let width = 27. + name.chars().count() as f32 * 13.;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, 28.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, enabled, selected, name));
    let painter = ui.painter();
    let accent = selected || response.has_focus() || (enabled && response.hovered());
    if selected {
        painter.rect(rect, 1, PANEL, Stroke::new(1_f32, LINE), StrokeKind::Inside);
        painter.hline(rect.x_range(), rect.top() + 1., Stroke::new(2_f32, ACCENT));
    } else if accent {
        painter.rect_filled(rect, 1, SOFT);
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(13.),
        if accent { ACCENT } else { INK },
    );
    if dirty {
        painter.circle_filled(pos2(rect.right() - 7., rect.center().y), 2.5, AMBER);
    }
    response
}

fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(8., 18.), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1_f32, LINE));
}
