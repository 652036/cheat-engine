use crate::{
    Confirmation, FileTask, Studio, Tab,
    documents::{LiveSession, file_label},
    egui,
    theme::{
        self, ACCENT, AMBER, DEEP, ERROR, INK, LINE, MUTED, PANEL, SOFT, heading, mono, muted,
        primary, quiet,
    },
};
use egui::{
    Align, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Modal, Modifiers, Pos2,
    Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TopBottomPanel, Ui, Vec2,
};

const HEADER_ACCENT: Color32 = Color32::from_rgb(192, 225, 180);
const HEADER_TEXT: Color32 = Color32::from_rgb(246, 250, 240);
const HEADER_MUTED: Color32 = Color32::from_rgb(182, 200, 186);
const HEADER_LINE: Color32 = Color32::from_rgb(68, 101, 88);

impl Studio {
    pub(super) fn header(&mut self, ctx: &Context) {
        TopBottomPanel::top("workbench-header")
            .exact_height(73.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(DEEP)
                    .inner_margin(Margin::symmetric(24, 10)),
            )
            .show(ctx, |ui| {
                ui.set_min_height(42.0);
                ui.horizontal_centered(|ui| {
                    brand_mark(ui, 37.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(heading("Cheat Engine", 22.0).color(HEADER_TEXT));
                        ui.label(heading("Rust 工作台", 11.0).color(HEADER_ACCENT));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if header_button(ui, "快捷键", self.file_job.is_none()).clicked() {
                            self.show_shortcuts = true;
                        }
                        if header_button(ui, "教程", self.file_job.is_none()).clicked() {
                            self.request_tutorial();
                        }
                        let live = self.live.is_some();
                        let live_label = if live { "断开连接" } else { "连接…" };
                        if header_button(ui, live_label, self.file_job.is_none())
                            .on_hover_text("连接目标程序主动发布的协作缓冲区")
                            .clicked()
                        {
                            if self.live.as_ref().is_some_and(LiveSession::pending) {
                                self.confirmation = Some(Confirmation::DisconnectLive);
                            } else if self.live.is_some() {
                                self.disconnect_live();
                            } else {
                                self.open_file_dialog(FileTask::ConnectLive);
                            }
                        }
                        if header_button(
                            ui,
                            "另存快照…",
                            self.file_job.is_none() && self.editor.is_some(),
                        )
                        .on_hover_text("Ctrl+S")
                        .clicked()
                        {
                            self.open_file_dialog(FileTask::SaveSnapshot);
                        }
                        if header_button(ui, "打开快照…", self.file_job.is_none())
                            .on_hover_text("Ctrl+O")
                            .clicked()
                        {
                            self.open_file_dialog(FileTask::OpenSnapshot);
                        }
                    });
                });
            });

        TopBottomPanel::top("target-context")
            .exact_height(47.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(24, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let busy = self.file_job.is_some();
                    if let Some(image) = self.snapshot() {
                        let bytes = theme::format_size(image.len());
                        let base = format!("0x{:X}", image.base());
                        let extent = format!("0x{:X} – 0x{:X}", image.base(), image.last());
                        let live = self.live.as_ref();
                        let (source, label) = if let Some(live) = live {
                            ("协作", file_label(live.name()))
                        } else if self.tutorial.is_some() {
                            ("教程", "内置练习快照".to_owned())
                        } else {
                            let label = self
                                .active_path
                                .as_ref()
                                .map_or_else(|| "未命名快照".to_owned(), |path| file_label(path));
                            ("离线", label)
                        };
                        badge(ui, source);
                        let response = ui.add_sized(
                            [
                                label
                                    .chars()
                                    .map(|ch| if ch.is_ascii() { 7.7 } else { 14.2 })
                                    .sum::<f32>()
                                    .clamp(34.0, 185.0)
                                    + 8.0,
                                27.0,
                            ],
                            egui::Label::new(heading(&label, 14.0))
                                .truncate()
                                .show_tooltip_when_elided(false),
                        );
                        if let Some(path) = self
                            .active_path
                            .as_deref()
                            .or_else(|| live.map(LiveSession::name))
                        {
                            response.on_hover_ui(|ui| {
                                ui.label(
                                    theme::preview(path.to_string_lossy().as_ref(), 240).as_ref(),
                                );
                            });
                        } else {
                            response.on_hover_text(label);
                        }
                        pipe(ui);
                        spec(ui, "基址", base).on_hover_text(extent);
                        spec(ui, "大小", bytes);
                        if let Some(live) = live {
                            let label = if !live.ready() {
                                "暂不可读".to_owned()
                            } else if live.pending() {
                                "等待写入确认".to_owned()
                            } else if live.read_only() {
                                format!("只读 · 版本 {}", live.generation())
                            } else {
                                format!("版本 {}", live.generation())
                            };
                            ui.label(muted(label).small())
                                .on_hover_text(format!("{} 个可写区间", live.write_ranges()));
                        } else if self.tab != Tab::Scan
                            && let Some(tutorial) = self.tutorial.as_ref()
                            && let Some(health) = tutorial.health_display(image)
                        {
                            spec(ui, "生命值", format!("{health} HP"));
                        }
                        if self.snapshot_dirty() {
                            ui.label(RichText::new("● 未保存").small().color(AMBER));
                        }
                        let can_undo = !busy
                            && live.is_none()
                            && self.editor.as_ref().is_some_and(ce_core::Editor::can_undo);
                        let can_redo = !busy
                            && live.is_none()
                            && self.editor.as_ref().is_some_and(ce_core::Editor::can_redo);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(can_redo, egui::Button::new("重做"))
                                .on_hover_text("Ctrl+Shift+Z")
                                .clicked()
                            {
                                self.edit_history(true);
                            }
                            if ui
                                .add_enabled(can_undo, egui::Button::new("撤销"))
                                .on_hover_text("Ctrl+Z")
                                .clicked()
                            {
                                self.edit_history(false);
                            }
                        });
                    } else {
                        ui.label(heading("尚未载入快照", 13.5).color(MUTED));
                        ui.add_space(4.0);
                        ui.label(muted("可载入二进制快照、打开教程或连接协作缓冲区。").small());
                    }
                });
            });

        TopBottomPanel::top("workspace-navigation")
            .exact_height(43.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(24, 0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (index, tab) in Tab::ALL.into_iter().enumerate() {
                        let active = self.tab == tab;
                        if nav_button(ui, tab.label(), active)
                            .on_hover_text(format!("Ctrl+{}", index + 1))
                            .clicked()
                        {
                            self.tab = tab;
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.table_dirty {
                            ui.label(RichText::new("● 地址表未保存").small().color(AMBER));
                        } else if let Some(path) = self.table_path.as_ref() {
                            ui.label(muted(format!("地址表 · {}", file_label(path))).small())
                                .on_hover_text(path.display().to_string());
                        }
                    });
                });
                ui.painter().line_segment(
                    [ui.max_rect().left_bottom(), ui.max_rect().right_bottom()],
                    Stroke::new(1.0_f32, LINE),
                );
            });
    }

    pub(super) fn footer(&mut self, ctx: &Context) {
        TopBottomPanel::bottom("status")
            .exact_height(39.0)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(24, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let color = if self.status.is_error { ERROR } else { ACCENT };
                    let (marker, _) = ui.allocate_exact_size(Vec2::new(13.0, 21.0), Sense::hover());
                    ui.painter().circle_filled(marker.center(), 3.3, color);
                    if self.file_job.is_some() {
                        ui.spinner();
                    }
                    let on_right = if self.warnings.is_empty() {
                        134.0
                    } else {
                        246.0
                    };
                    let room = (ui.available_width() - on_right)
                        .min(self.status.message.chars().count().min(100) as f32 * 13.0 + 5.0);
                    ui.add_sized(
                        [room.max(40.0), 21.0],
                        egui::Label::new(
                            RichText::new(&self.status.message)
                                .size(12.0)
                                .color(if self.status.is_error { ERROR } else { MUTED }),
                        )
                        .truncate()
                        .show_tooltip_when_elided(false),
                    )
                    .on_hover_text(&self.status.message);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("小端序 · LE").size(11.5).color(MUTED));
                        if !self.warnings.is_empty()
                            && ui
                                .small_button(
                                    RichText::new(format!("导入提示 {}", self.warnings.len()))
                                        .color(AMBER),
                                )
                                .clicked()
                        {
                            self.show_warnings = true;
                        }
                    });
                });
            });
    }

    pub(super) fn welcome(&mut self, ui: &mut Ui) {
        let mut action = None;
        ui.add_space((ui.available_height() * 0.09).min(50.0));
        let max_width = ui.available_width().min(1114.0);
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - max_width) / 2.0).max(0.0));
            Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0_f32, LINE))
                .corner_radius(16)
                .show(ui, |ui| {
                    ui.set_width(max_width);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.horizontal_top(|ui| {
                        let left_width = max_width * 0.52;
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_width, 322.0),
                            Layout::centered_and_justified(egui::Direction::TopDown),
                            |ui| {
                                ui.set_min_size(Vec2::new(left_width, 322.0));
                                Frame::new().inner_margin(Margin::same(32)).show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.label(heading(
                                            "载入快照，开始分析",
                                            if max_width < 980.0 { 30.0 } else { 37.0 },
                                        ));
                                        ui.add_space(6.0);
                                        ui.label(
                                            muted(
                                                "扫描数值、定位地址，查看并编辑你自己的离线数据。",
                                            )
                                            .size(15.0),
                                        );
                                        ui.add_space(22.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            if primary(ui, "打开快照…").clicked() {
                                                action = Some(WelcomeAction::File(
                                                    FileTask::OpenSnapshot,
                                                ));
                                            }
                                            if quiet(ui, "连接协作缓冲区…").clicked() {
                                                action = Some(WelcomeAction::File(
                                                    FileTask::ConnectLive,
                                                ));
                                            }
                                        });
                                        ui.add_space(13.0);
                                        if ui.link("打开扫描会话…").clicked() {
                                            action = Some(WelcomeAction::File(
                                                FileTask::OpenScanSession,
                                            ));
                                        }
                                    });
                                });
                            },
                        );
                        let right = max_width - left_width;
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(right, 322.0), Sense::hover());
                        draw_welcome_map(ui, rect);
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(28.0, 22.0))),
                            |ui| {
                                ui.allocate_ui_with_layout(
                                    ui.available_size(),
                                    Layout::bottom_up(Align::Min),
                                    |ui| {
                                        if tutorial_cta(ui).clicked() {
                                            action = Some(WelcomeAction::Tutorial);
                                        }
                                        ui.add_space(3.0);
                                        ui.label(
                                            RichText::new("从生命值扫描练习入手。")
                                                .size(13.0)
                                                .color(HEADER_MUTED),
                                        );
                                        ui.label(heading("随附交互教程", 23.0).color(HEADER_TEXT));
                                    },
                                );
                            },
                        );
                    });
                });
        });
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - max_width) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing.x = 13.0;
            let width = (max_width - 13.0) / 2.0;
            if welcome_shortcut(
                ui,
                width,
                "导入地址表",
                "载入现有 Cheat Engine 地址表（.CT）。",
            )
            .clicked()
            {
                action = Some(WelcomeAction::File(FileTask::ImportTable));
            }
            if welcome_shortcut(ui, width, "分析文件", "查看可执行文件的格式、分节及汇编。")
                .clicked()
            {
                action = Some(WelcomeAction::File(FileTask::OpenAnalysis));
            }
        });
        match action {
            Some(WelcomeAction::File(task)) => self.open_file_dialog(task),
            Some(WelcomeAction::Tutorial) => self.request_tutorial(),
            None => {}
        }
    }

    pub(super) fn shortcuts(&mut self, ctx: &Context) {
        let command = Modifiers::COMMAND;
        let shift_command = Modifiers {
            shift: true,
            ..command
        };
        for (key, tab) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
            .into_iter()
            .zip(Tab::ALL)
        {
            if ctx.input_mut(|input| input.consume_key(command, key)) {
                self.tab = tab;
                return;
            }
        }
        if ctx.input_mut(|input| input.consume_key(shift_command, Key::O)) {
            self.open_file_dialog(FileTask::OpenScanSession);
        } else if ctx.input_mut(|input| input.consume_key(command, Key::O)) {
            self.open_file_dialog(FileTask::OpenSnapshot);
        } else if ctx.input_mut(|input| input.consume_key(command, Key::S)) {
            self.open_file_dialog(if self.tab == Tab::Table {
                FileTask::ExportTable
            } else {
                FileTask::SaveSnapshot
            });
        } else {
            let text_editing = ctx
                .memory(|memory| memory.focused())
                .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
            if !text_editing {
                if ctx.input_mut(|input| {
                    input.consume_key(shift_command, Key::Z) || input.consume_key(command, Key::Y)
                }) {
                    self.edit_history(true);
                } else if ctx.input_mut(|input| input.consume_key(command, Key::Z)) {
                    self.edit_history(false);
                }
            }
        }
        self.scan_shortcuts(ctx);
    }

    pub(super) fn dialogs(&mut self, ctx: &Context) {
        self.file_dialog_ui(ctx);
        if let Some(confirmation) = self.confirmation.as_ref() {
            let (title, contents, approve) = match confirmation {
                Confirmation::StartTutorial => (
                    "切换到教程快照？",
                    self.replace_message("继续将打开内置练习快照。"),
                    "打开教程",
                ),
                Confirmation::ResetTutorial => (
                    "重置交互教程？",
                    "教程快照恢复为初始状态。当前快照的未保存修改将丢失。".into(),
                    "重置教程",
                ),
                Confirmation::ReplaceSnapshot { path, .. } => (
                    "替换当前快照？",
                    self.replace_message(&format!("继续将载入 {}。", file_label(path))),
                    "载入新快照",
                ),
                Confirmation::ReplaceWithLive(_) => (
                    "切换到协作缓冲区？",
                    self.replace_message("继续将连接指定协作缓冲区。"),
                    "继续连接",
                ),
                Confirmation::ReplaceScanSession(_, path) => (
                    "打开离线扫描会话？",
                    self.replace_message(&format!(
                        "继续将载入 {} 中保存的快照。",
                        file_label(path)
                    )),
                    "打开会话",
                ),
                Confirmation::ReplaceTable(_, path) => (
                    "替换当前地址表？",
                    format!("当前地址表有未保存修改。继续将导入 {}。", file_label(path)),
                    "导入并替换",
                ),
                Confirmation::Overwrite(_, path) => (
                    "覆盖此文件？",
                    format!("该路径已有文件。确认后将替换它。\n{}", path.display()),
                    "覆盖文件",
                ),
                Confirmation::DisconnectLive => (
                    "断开协作连接？",
                    "协作写入请求正在处理，目标程序仍可能完成该请求。".into(),
                    "断开连接",
                ),
                Confirmation::Close => ("关闭工作台？", self.close_message(), "确认关闭"),
            };
            let modal = Modal::new(Id::new("confirm-document")).show(ctx, |ui| {
                ui.set_width(430.0);
                ui.label(heading(title, 20.0));
                ui.add_space(7.0);
                ui.label(muted(contents));
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, approve).clicked() {
                        return Some(true);
                    }
                    if quiet(ui, "取消").clicked() {
                        return Some(false);
                    }
                    None
                })
                .inner
            });
            if modal.should_close() || modal.inner == Some(false) {
                self.confirmation = None;
            } else if modal.inner == Some(true) {
                match self.confirmation.take().expect("confirmation present") {
                    Confirmation::StartTutorial | Confirmation::ResetTutorial => {
                        self.start_tutorial()
                    }
                    Confirmation::ReplaceSnapshot {
                        image,
                        path,
                        preserve_scan,
                    } => {
                        self.open_loaded_snapshot(image, path, preserve_scan);
                    }
                    Confirmation::ReplaceWithLive(session) => self.replace_with_live(*session),
                    Confirmation::ReplaceScanSession(scan, path) => {
                        self.open_scan_session(scan, path)
                    }
                    Confirmation::ReplaceTable(import, path) => {
                        self.open_loaded_table(import, path)
                    }
                    Confirmation::Overwrite(task, path) => self.save_document(task, path, true),
                    Confirmation::DisconnectLive => self.disconnect_live(),
                    Confirmation::Close => {
                        self.allow_close = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }

        if self.show_warnings {
            let response = Modal::new(Id::new("ct-import-warnings")).show(ctx, |ui| {
                ui.set_width(480.0);
                ui.label(heading("地址表导入提示", 22.0));
                ui.label(muted("地址表中的数据条目已载入，未处理的内容列在下方。"));
                ui.add_space(6.0);
                ScrollArea::vertical().max_height(265.0).show_rows(
                    ui,
                    22.0,
                    self.warnings.len(),
                    |ui, rows| {
                        for index in rows {
                            let warning = &self.warnings[index];
                            let response = ui.add(
                                egui::Label::new(
                                    RichText::new(theme::preview(warning, 160)).color(AMBER),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            );
                            response
                                .on_hover_ui(|ui| {
                                    ui.label(theme::preview(warning, 400).as_ref());
                                })
                                .context_menu(|ui| {
                                    if ui.button("复制完整提示").clicked() {
                                        ui.ctx().copy_text(warning.clone());
                                        ui.close();
                                    }
                                });
                        }
                    },
                );
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    primary(ui, "关闭提示").clicked()
                })
                .inner
            });
            if response.inner || response.should_close() {
                self.show_warnings = false;
            }
        }

        if self.show_shortcuts {
            let response = Modal::new(Id::new("keyboard-shortcuts")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(heading("键盘快捷键", 22.0));
                ui.add_space(8.0);
                egui::Grid::new("shortcut-reference")
                    .num_columns(2)
                    .spacing([25.0, 9.0])
                    .show(ui, |ui| {
                        for (keys, action) in [
                            ("Ctrl+O", "打开快照"),
                            ("Ctrl+Shift+O", "打开扫描会话"),
                            ("Ctrl+S", "另存快照或导出当前地址表"),
                            ("Ctrl+1 … Ctrl+5", "切换工作区"),
                            ("Ctrl+Z / Ctrl+Shift+Z", "撤销或重做快照编辑"),
                            ("F5", "开始扫描"),
                            ("Esc", "取消扫描或关闭对话框"),
                            ("↑ / ↓ / Enter", "选中扫描结果后移动焦点或查看内存"),
                        ] {
                            ui.label(mono(keys).color(ACCENT));
                            ui.label(action);
                            ui.end_row();
                        }
                    });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    primary(ui, "完成").clicked()
                })
                .inner
            });
            if response.inner || response.should_close() {
                self.show_shortcuts = false;
            }
        }
    }

    fn close_message(&self) -> String {
        let pending = [
            self.snapshot_dirty().then_some("快照"),
            self.table_dirty.then_some("地址表"),
            self.has_unsaved_structure().then_some("结构布局"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if pending.is_empty() {
            "协作写入请求正在处理，目标程序仍可能完成该请求。".into()
        } else {
            format!(
                "{}有未保存修改。关闭后，这些修改将丢失。",
                pending.join("、")
            )
        }
    }

    fn replace_message(&self, next: &str) -> String {
        if self.snapshot_dirty() {
            format!("当前快照有未保存修改。{next}")
        } else {
            format!("协作写入请求正在处理，目标程序仍可能完成该请求。{next}")
        }
    }
}

enum WelcomeAction {
    File(FileTask),
    Tutorial,
}

fn header_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    ui.scope(|ui| {
        let ws = &mut ui.style_mut().visuals.widgets;
        for (widget, fill, border) in [
            (&mut ws.inactive, DEEP, HEADER_LINE),
            (
                &mut ws.hovered,
                Color32::from_rgb(35, 73, 59),
                HEADER_ACCENT,
            ),
            (&mut ws.active, ACCENT, HEADER_ACCENT),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0_f32, border);
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(RichText::new(label).color(HEADER_TEXT).size(13.0))
                .min_size(Vec2::new(48.0, 32.0)),
        )
    })
    .inner
}

fn nav_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(99.0, 41.0), Sense::click());
    if active || response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(0.0, 2.0)), CornerRadius::same(4), SOFT);
    }
    if active {
        let underline =
            Rect::from_min_max(rect.left_bottom() - vec2(0.0, 2.0), rect.right_bottom());
        ui.painter().rect_filled(underline, 0, ACCENT);
    }
    ui.put(
        rect,
        egui::Label::new(heading(label, 13.0).color(if active { ACCENT } else { MUTED })),
    );
    response
}

fn badge(ui: &mut Ui, label: &str) {
    Frame::new()
        .fill(SOFT)
        .inner_margin(Margin::symmetric(8, 3))
        .corner_radius(6)
        .show(ui, |ui| {
            ui.label(heading(label, 11.5).color(ACCENT));
        });
}

fn pipe(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(6.0, 22.0), Sense::hover());
    ui.painter().line_segment(
        [
            rect.center_top() + vec2(0.0, 3.0),
            rect.center_bottom() - vec2(0.0, 3.0),
        ],
        Stroke::new(1.0_f32, LINE),
    );
}

fn spec(ui: &mut Ui, label: &str, value: String) -> Response {
    ui.horizontal(|ui| {
        ui.label(muted(label).small());
        ui.label(mono(value).color(INK))
    })
    .inner
}

fn welcome_shortcut(ui: &mut Ui, width: f32, title: &str, description: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 74.0), Sense::click());
    let fill = if response.hovered() { SOFT } else { PANEL };
    ui.painter().rect(
        rect,
        10,
        fill,
        Stroke::new(1.0_f32, LINE),
        StrokeKind::Inside,
    );
    let mut inset = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(15.0, 10.0))));
    inset.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(heading(title, 15.0));
            ui.label(muted(description).size(12.0));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(heading("→", 21.0).color(ACCENT));
        });
    });
    response
}

fn tutorial_cta(ui: &mut Ui) -> Response {
    ui.scope(|ui| {
        let ws = &mut ui.style_mut().visuals.widgets;
        ws.inactive.weak_bg_fill = HEADER_ACCENT;
        ws.inactive.bg_fill = HEADER_ACCENT;
        ws.inactive.bg_stroke = Stroke::NONE;
        ws.hovered.weak_bg_fill = HEADER_TEXT;
        ws.hovered.bg_stroke = Stroke::NONE;
        ui.add(
            egui::Button::new(heading("开始交互教程", 13.0).color(DEEP))
                .min_size(vec2(110.0, 33.0)),
        )
    })
    .inner
}

fn brand_mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, 9, HEADER_ACCENT);
    let center = rect.center();
    for y in [-1.0, 1.0] {
        for x in [-1.0, 1.0] {
            let point = center + vec2(x * 6.2, y * 6.2);
            let cell = Rect::from_center_size(point, Vec2::splat(7.8));
            if x == 1.0 && y == -1.0 {
                ui.painter().rect_filled(cell, 1, DEEP);
            } else {
                ui.painter()
                    .rect_stroke(cell, 1, Stroke::new(1.4_f32, DEEP), StrokeKind::Inside);
            }
        }
    }
}

fn draw_welcome_map(ui: &Ui, rect: Rect) {
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CornerRadius {
            nw: 0,
            ne: 15,
            sw: 0,
            se: 15,
        },
        DEEP,
    );
    let clip = rect.shrink2(vec2(22.0, 16.0));
    let painter = painter.with_clip_rect(clip);
    let unit = 24.0;
    let origin = pos(clip.center().x - unit * 5.0, clip.top() + 7.0);
    for row in 0..6 {
        for col in 0..11 {
            let offset = vec2(col as f32 * unit, row as f32 * unit);
            let cell = Rect::from_min_size(origin + offset, Vec2::splat(19.0));
            let border = Color32::from_rgb(63, 98, 82);
            let selected = [
                (1, 2),
                (2, 2),
                (3, 2),
                (3, 3),
                (4, 3),
                (7, 1),
                (8, 1),
                (9, 1),
            ]
            .contains(&(col, row));
            if selected {
                painter.rect_filled(cell, 3, Color32::from_rgb(102, 151, 106));
            }
            painter.rect_stroke(cell, 3, Stroke::new(1.0_f32, border), StrokeKind::Inside);
        }
    }
    let from = origin + vec2(4.0 * unit + 9.5, 3.0 * unit + 9.5);
    let to = origin + vec2(7.0 * unit + 9.5, unit + 9.5);
    painter.add(egui::Shape::line(
        vec![from, pos(to.x, from.y), to],
        Stroke::new(1.6_f32, HEADER_ACCENT),
    ));
    painter.circle_filled(from, 3.8, HEADER_ACCENT);
    painter.circle_filled(to, 3.8, HEADER_ACCENT);
}

pub(super) fn app_icon() -> egui::IconData {
    let size = 48;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let inside = (4..44).contains(&x) && (4..44).contains(&y);
            let cells = [
                (12..22, 12..22, false),
                (26..36, 12..22, true),
                (12..22, 26..36, false),
                (26..36, 26..36, false),
            ];
            let dark = cells.into_iter().any(|(h, v, fill)| {
                h.contains(&x)
                    && v.contains(&y)
                    && (fill
                        || x < h.start + 2
                        || x >= h.end - 2
                        || y < v.start + 2
                        || y >= v.end - 2)
            });
            let bytes = if !inside {
                [0, 0, 0, 0]
            } else if dark {
                DEEP.to_array()
            } else {
                HEADER_ACCENT.to_array()
            };
            rgba.extend_from_slice(&bytes);
        }
    }
    egui::IconData {
        rgba,
        width: size,
        height: size,
    }
}

const fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}
const fn pos(x: f32, y: f32) -> Pos2 {
    Pos2::new(x, y)
}
