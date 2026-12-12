use super::*;
use egui::{Align2, Color32, FontId, Rect, Sense};

#[derive(Clone, Copy)]
struct Row<'a> {
    entry: &'a TableEntry,
    depth: usize,
}

const HEADERS: [&str; 6] = ["激活", "描述", "地址", "类型", "当前值", "状态"];

fn cells(rect: Rect) -> [Rect; 6] {
    let remaining = (rect.width() - 44.0 - 115.0 - 78.0).max(160.0);
    let mut x = rect.left();
    [
        44.0,
        remaining * 0.40,
        remaining * 0.34,
        115.0,
        remaining * 0.26,
        78.0,
    ]
    .map(|width| {
        let cell = Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(width, rect.height()));
        x += width;
        cell
    })
}

fn paint_cell(ui: &egui::Ui, rect: Rect, text: &str, color: Color32, mono: bool) {
    if rect.width() < 8.0 {
        return;
    }
    let font = if mono {
        FontId::monospace(12.5)
    } else {
        FontId::proportional(13.0)
    };
    let text = theme::preview(text, 128).replace(['\n', '\r', '\t'], " ");
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .text(
            rect.left_center() + egui::vec2(6.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            font,
            color,
        );
}

fn bar_button(
    ui: &mut egui::Ui,
    enabled: bool,
    text: &str,
    action: Action,
    next: &mut Option<Action>,
) {
    if ui.add_enabled(enabled, egui::Button::new(text)).clicked() {
        *next = Some(action);
        ui.close_kind(egui::UiKind::Menu);
    }
}

impl WatchView {
    pub(super) fn panel(&mut self, ui: &mut egui::Ui, app: &Studio, dock: bool) -> Option<Action> {
        let mut action = None;
        if ui.input(|i| i.pointer.any_pressed()) && !egui::Popup::is_any_open(ui.ctx()) {
            self.focused = ui.input(|i| {
                i.pointer
                    .interact_pos()
                    .is_some_and(|p| ui.max_rect().contains(p))
            });
        }
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 3.0);
        self.toolbar(ui, app, dock, &mut action);
        let rows = self.rows(&app.table);
        let height = (ui.available_height() - if dock { 30.0 } else { 62.0 }).max(46.0);
        egui::Frame::new()
            .fill(theme::PANEL)
            .stroke((1.0, theme::LINE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(height);
                ui.spacing_mut().item_spacing.y = 0.0;
                let (header, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_HEIGHT),
                    Sense::hover(),
                );
                ui.painter().rect_filled(header, 0.0, theme::PAPER);
                for (rect, title) in cells(header).into_iter().zip(HEADERS) {
                    paint_cell(ui, rect, title, theme::DEEP, false);
                    ui.painter()
                        .line_segment([rect.right_top(), rect.right_bottom()], (1.0, theme::LINE));
                }
                if rows.is_empty() {
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        ui.label(theme::muted(if self.filter.is_empty() {
                            "双击扫描结果加入地址表，或手动添加地址"
                        } else {
                            "没有匹配的条目"
                        }));
                    });
                    return;
                }
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("record-rows", dock))
                    .auto_shrink([false, false])
                    .max_height(height - ROW_HEIGHT);
                if let Some(index) = self
                    .scroll_to
                    .take()
                    .and_then(|id| rows.iter().position(|r| r.entry.id == id))
                {
                    area = area.vertical_scroll_offset(
                        (index as f32 * ROW_HEIGHT - (height - 2.0 * ROW_HEIGHT) * 0.5).max(0.0),
                    );
                }
                area.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                    for index in range {
                        ui.push_id(rows[index].entry.id, |ui| {
                            self.row(ui, app, &rows, index, &mut action)
                        });
                    }
                });
            });
        self.value_bar(ui, app, &mut action);
        if !dock {
            self.information(ui, app, rows.len());
        }
        action
    }

    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        app: &Studio,
        dock: bool,
        action: &mut Option<Action>,
    ) {
        ui.horizontal(|ui| {
            theme::section(ui, "地址表");
            if ui.button("手动添加地址").on_hover_text("Insert").clicked() {
                *action = Some(Action::New(None, false));
            }
            if ui.button("新建组").clicked() {
                *action = Some(Action::New(None, true));
            }
            bar_button(ui, true, "导入 CT", Action::Import, action);
            bar_button(
                ui,
                app.can_export_table(),
                "导出 CT",
                Action::Export,
                action,
            );
            ui.menu_button("操作", |ui| self.commands(ui, app, action));
            if ui.button("符号与设置").clicked() {
                *action = Some(Action::Settings);
            }
            if !dock {
                bar_button(ui, self.history.can_undo(), "撤销", Action::Undo, action);
                bar_button(ui, self.history.can_redo(), "重做", Action::Redo, action);
            }
            let width =
                (ui.available_width() - if dock { 210.0 } else { 137.0 }).clamp(74.0, 305.0);
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text("描述 / 地址 / #ID")
                        .char_limit(256)
                        .desired_width(width),
                )
                .changed()
            {
                self.select_many(Ids::new(), None, false);
            }
            let status = if self.freeze_report.is_some() || !self.freeze_errors.is_empty() {
                egui::RichText::new("冻结异常").color(theme::ERROR)
            } else {
                theme::muted(format!(
                    "选 {}  锁 {}  键 {}",
                    self.multi.len(),
                    self.frozen.len(),
                    self.armed.len()
                ))
            };
            let detail = self
                .freeze_report
                .as_deref()
                .or_else(|| self.freeze_errors.values().next().map(String::as_str))
                .unwrap_or("已选条目、冻结数、已授权热键数");
            ui.label(status)
                .on_hover_text(theme::preview(detail, 160).into_owned());
            if dock {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("收起").on_hover_text("F6").clicked() {
                        *action = Some(Action::Hide);
                    }
                    if ui.small_button("管理").clicked() {
                        *action = Some(Action::Full);
                    }
                });
            }
        });
    }

    fn commands(&mut self, ui: &mut egui::Ui, app: &Studio, action: &mut Option<Action>) {
        let selected = !self.multi.is_empty();
        if let Some(id) = self.selected {
            bar_button(
                ui,
                self.multi.len() == 1,
                "编辑条目    Enter",
                Action::Edit(id),
                action,
            );
            bar_button(
                ui,
                self.multi.len() == 1,
                "添加子项",
                Action::New(Some(id), false),
                action,
            );
            bar_button(
                ui,
                self.multi.len() == 1,
                "添加子组",
                Action::New(Some(id), true),
                action,
            );
            bar_button(
                ui,
                self.multi.len() == 1,
                "管理热键",
                Action::Hotkeys(id),
                action,
            );
            ui.separator();
        }
        ui.menu_button("选择和分组", |ui| {
            if ui.button("全选可见项    Ctrl+A").clicked() {
                self.select_all(&app.table);
                ui.close();
            }
            if ui.button("取消选择").clicked() {
                self.select_many(Ids::new(), None, false);
                ui.close();
            }
            if ui.button("展开全部").clicked() {
                self.collapsed.clear();
                ui.close();
            }
            if ui.button("折叠全部").clicked() {
                self.collapsed = app
                    .table
                    .iter()
                    .filter(|e| !e.children.is_empty())
                    .map(|e| e.id)
                    .collect();
                self.select_many(Ids::new(), None, false);
                ui.close();
            }
            bar_button(ui, selected, "移动到分组…", Action::Reparent, action);
        });
        ui.menu_button("显示格式", |ui| {
            bar_button(ui, selected, "十六进制", Action::Hex(true), action);
            bar_button(ui, selected, "十进制", Action::Hex(false), action);
            bar_button(ui, selected, "有符号整数", Action::Signed(true), action);
            bar_button(ui, selected, "无符号整数", Action::Signed(false), action);
        });
        bar_button(ui, selected, "复制    Ctrl+C", Action::Copy, action);
        bar_button(
            ui,
            self.clipboard.is_some(),
            "粘贴已复制条目…",
            Action::Paste(None),
            action,
        );
        bar_button(
            ui,
            selected,
            "创建副本    Ctrl+D",
            Action::Duplicate,
            action,
        );
        bar_button(
            ui,
            selected,
            "上移    Alt+↑",
            Action::Reorder(RecordMove::Up),
            action,
        );
        bar_button(
            ui,
            selected,
            "下移    Alt+↓",
            Action::Reorder(RecordMove::Down),
            action,
        );
        bar_button(ui, selected, "批量调整地址…", Action::Relocate, action);
        bar_button(ui, selected, "删除…    Delete", Action::Delete, action);
        ui.separator();
        bar_button(
            ui,
            selected && app.snapshot().is_some(),
            "暂存所选值",
            Action::Capture,
            action,
        );
        bar_button(
            ui,
            !self.checkpoint.is_empty() && app.can_apply_patches(),
            &format!("恢复暂存值（{} 项）", self.checkpoint.len()),
            Action::Restore,
            action,
        );
        bar_button(
            ui,
            !self.frozen.is_empty() || !self.armed.is_empty(),
            "解除全部冻结和热键",
            Action::Release,
            action,
        );
        ui.separator();
        bar_button(
            ui,
            self.history.can_undo(),
            "撤销表格编辑    Alt+Z",
            Action::Undo,
            action,
        );
        bar_button(
            ui,
            self.history.can_redo(),
            "重做表格编辑    Alt+Y",
            Action::Redo,
            action,
        );
    }

    fn rows<'a>(&self, table: &'a Table) -> Vec<Row<'a>> {
        let mut result = Vec::new();
        let filter = self.filter.trim().to_lowercase();
        fn walk<'a>(
            items: &'a [TableEntry],
            depth: usize,
            closed: &Ids,
            filter: &str,
            result: &mut Vec<Row<'a>>,
        ) {
            for entry in items {
                if filter.is_empty()
                    || entry.description.to_lowercase().contains(filter)
                    || format!("#{}", entry.id) == filter
                    || entry
                        .address
                        .as_ref()
                        .is_some_and(|a| a.expression().to_lowercase().contains(filter))
                {
                    result.push(Row { entry, depth });
                }
                if !filter.is_empty() || !closed.contains(&entry.id) {
                    walk(&entry.children, depth + 1, closed, filter, result);
                }
            }
        }
        walk(&table.entries, 0, &self.collapsed, &filter, &mut result);
        result
    }

    pub(super) fn select_all(&mut self, table: &Table) {
        let rows = self.rows(table);
        self.select_many(
            rows.iter().map(|row| row.entry.id).collect(),
            rows.first().map(|row| row.entry.id),
            false,
        );
    }

    fn select_row(&mut self, rows: &[Row<'_>], index: usize, modifiers: egui::Modifiers) {
        let id = rows[index].entry.id;
        if modifiers.shift
            && let Some(anchor) = self.anchor
            && let Some(start) = rows.iter().position(|r| r.entry.id == anchor)
        {
            let mut ids = if modifiers.command || modifiers.ctrl {
                self.multi.clone()
            } else {
                Ids::new()
            };
            ids.extend(
                rows[start.min(index)..=start.max(index)]
                    .iter()
                    .map(|r| r.entry.id),
            );
            self.select_many(ids, Some(id), false);
            self.anchor = Some(anchor);
        } else if modifiers.command || modifiers.ctrl {
            let mut ids = self.multi.clone();
            if !ids.insert(id) {
                ids.remove(&id);
            }
            self.select_many(ids, Some(id), false);
        } else {
            self.select(id, false);
        }
    }

    pub(super) fn step_selection(&mut self, table: &Table, up: bool, shift: bool) {
        let rows = self.rows(table);
        if rows.is_empty() {
            return;
        }
        let current = rows.iter().position(|r| Some(r.entry.id) == self.selected);
        let index = current.map_or(0, |i| {
            if up {
                i.saturating_sub(1)
            } else {
                (i + 1).min(rows.len() - 1)
            }
        });
        self.select_row(
            &rows,
            index,
            egui::Modifiers {
                shift,
                ..Default::default()
            },
        );
        self.scroll_to = self.selected;
    }

    fn row(
        &mut self,
        ui: &mut egui::Ui,
        app: &Studio,
        rows: &[Row<'_>],
        index: usize,
        action: &mut Option<Action>,
    ) {
        let Row { entry, depth } = rows[index];
        let id = entry.id;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
        let [active, mut description, address, kind, value, status] = cells(rect);
        let selected = self.multi.contains(&id);
        if selected || ui.rect_contains_pointer(rect) {
            ui.painter()
                .rect_filled(rect, 0.0, if selected { theme::SOFT } else { theme::PAPER });
        }
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            (0.5, theme::LINE),
        );
        let pointer = entry
            .address
            .as_ref()
            .is_some_and(|a| !a.offsets.is_empty());
        let resolved = app.snapshot().and_then(|image| {
            entry.address.as_ref()?;
            Some(
                app.table
                    .resolve(id, image, self.pointer_width, &self.modules),
            )
        });
        let location = resolved.as_ref().and_then(|res| res.as_ref().ok()).copied();
        let expression = entry
            .address
            .as_ref()
            .map(Address::expression)
            .unwrap_or_default();
        let address_text = location.map_or_else(
            || expression.clone(),
            |a| format!("{}{a:08X}", if pointer { "P → " } else { "" }),
        );
        let error = resolved
            .as_ref()
            .and_then(|res| res.as_ref().err())
            .map(ToString::to_string);
        let frozen = self.frozen.mode(id);
        let writable = !entry.unresolved_type()
            && location
                .zip(entry.value_type)
                .is_some_and(|(a, t)| app.can_write_range(a, t.width()));
        if entry.value_type.is_some() {
            let mut locked = frozen.is_some();
            let check = Rect::from_center_size(active.center(), egui::vec2(18.0, 18.0));
            let response = ui
                .scope(|ui| {
                    if !writable && !locked {
                        ui.disable();
                    }
                    ui.put(check, egui::Checkbox::without_text(&mut locked))
                })
                .inner;
            if response.changed() {
                *action = Some(self.toggle(Ids::from([id])));
            }
            response.on_hover_text(if writable {
                "冻结或解冻此条目"
            } else {
                "当前范围不可写"
            });
        }
        description.min.x += (depth as f32 * 14.0).min(description.width() * 0.49);
        if !entry.children.is_empty() && self.filter.trim().is_empty() {
            let folded = self.collapsed.contains(&id);
            let arrow = Rect::from_min_size(description.min, egui::vec2(19.0, ROW_HEIGHT));
            let response = ui.interact(arrow, ui.id().with("fold"), Sense::click());
            paint_cell(
                ui,
                arrow,
                if folded { "+" } else { "−" },
                theme::ACCENT,
                false,
            );
            if response.clicked() {
                if folded {
                    self.collapsed.remove(&id);
                } else {
                    self.collapsed.insert(id);
                }
                self.select(id, false);
            }
        }
        let mut hit = rect;
        hit.min.x = description.min.x + 19.0;
        description.min.x = hit.min.x;
        let mut color = theme::INK;
        if let Some(bgr) = entry.metadata.color {
            let rgb = Color32::from_rgb(bgr as u8, (bgr >> 8) as u8, (bgr >> 16) as u8);
            let mark = Rect::from_center_size(
                description.left_center() + egui::vec2(5.0, 0.0),
                egui::vec2(7.0, 12.0),
            );
            ui.painter().rect_filled(mark, 1.0, rgb);
            ui.painter()
                .rect_stroke(mark, 1.0, (0.5, theme::MUTED), egui::StrokeKind::Inside);
            description.min.x += 10.0;
            if u32::from(rgb.r()) * 30 + u32::from(rgb.g()) * 59 + u32::from(rgb.b()) * 11 < 13_000
            {
                color = rgb;
            }
        }
        let name = if entry.description.is_empty() {
            "未命名"
        } else {
            &entry.description
        };
        paint_cell(ui, description, name, color, false);
        paint_cell(
            ui,
            address,
            &address_text,
            if error.is_some() {
                theme::ERROR
            } else {
                theme::INK
            },
            true,
        );
        let ty = entry.value_type.map_or_else(
            || "分组".to_string(),
            |ty| {
                let suffix = if entry.show_hex {
                    " / HEX"
                } else if entry.show_binary {
                    " / BIN"
                } else {
                    ""
                };
                match ty.kind() {
                    Kind::Bits => format!("位 {}+{}{}", ty.bit_start(), ty.len(), suffix),
                    Kind::Utf8 | Kind::Utf16 | Kind::CodePage(_) | Kind::Bytes => {
                        format!("{} [{}]", ty.kind(), ty.len())
                    }
                    _ => format!("{}{}", ty.kind(), suffix),
                }
            },
        );
        if entry.unresolved_custom() {
            paint_cell(ui, kind, "自定义 · 待绑定", theme::AMBER, false);
        } else if entry.metadata.unresolved_code_page {
            paint_cell(ui, kind, "待选代码页", theme::AMBER, false);
        } else {
            paint_cell(ui, kind, &ty, theme::MUTED, false);
        }
        let shown = match (entry.value_type, app.snapshot(), location) {
            _ if entry.unresolved_custom() => {
                Ok(entry.metadata.custom_name.as_deref().map_or_else(
                    || "未命名".to_owned(),
                    |name| theme::preview(name, 64).into_owned(),
                ))
            }
            (Some(ty), Some(image), Some(a)) if ty.width() > 256 => image
                .read(a, ty.width())
                .map(|_| format!("{} 字节", ty.width())),
            (Some(_), Some(image), Some(_)) => {
                app.table
                    .read_display(id, image, self.pointer_width, &self.modules)
            }
            (None, _, _) => Ok(format!("{} 个子项", entry.children.len())),
            _ => Ok("—".to_string()),
        };
        let error = error.or_else(|| shown.as_ref().err().map(ToString::to_string));
        paint_cell(
            ui,
            value,
            shown.as_deref().unwrap_or("??"),
            if error.is_some() {
                theme::ERROR
            } else {
                theme::INK
            },
            false,
        );
        let armed = self.armed.values().any(|(target, _)| *target == id);
        let state = if entry.unresolved_custom() {
            "待绑定"
        } else if error.is_some() || self.freeze_errors.contains_key(&id) {
            "异常"
        } else if let Some(mode) = frozen {
            mode.label()
        } else if armed {
            "热键已开"
        } else if !entry.metadata.hotkeys.is_empty() {
            "有热键"
        } else if entry.metadata.dropdown.is_some() || entry.metadata.dropdown_link.is_some() {
            "列表"
        } else {
            ""
        };
        paint_cell(
            ui,
            status,
            state,
            if state == "异常" {
                theme::ERROR
            } else {
                theme::ACCENT
            },
            false,
        );
        let response = ui.interact(hit, ui.id().with("row"), Sense::click());
        if response.secondary_clicked() && !selected {
            self.select(id, false);
        }
        if response.clicked() {
            self.select_row(rows, index, ui.input(|i| i.modifiers));
        }
        if response.double_clicked() {
            *action = Some(
                if writable
                    && response
                        .interact_pointer_pos()
                        .is_some_and(|p| value.contains(p))
                {
                    Action::EditValue(id)
                } else {
                    Action::Edit(id)
                },
            );
        }
        response.context_menu(|ui| self.commands(ui, app, action));
        response.on_hover_ui(|ui| {
            ui.label(format!("#{id}  {}", theme::preview(name, 128)));
            if let Some(custom) = &entry.metadata.custom_name {
                ui.label(format!("CE 类型名称　{}", theme::preview(custom, 120)));
            }
            if !expression.is_empty() {
                ui.label(theme::mono(theme::preview(&expression, 140).into_owned()));
            }
            if let Some(msg) = error.as_ref().or_else(|| self.freeze_errors.get(&id)) {
                feedback(ui, &theme::preview(msg, 145));
            }
            if let Ok(text) = shown {
                ui.label(theme::preview(&text, 160).into_owned());
            }
        });
    }

    fn value_bar(&mut self, ui: &mut egui::Ui, app: &Studio, action: &mut Option<Action>) {
        ui.horizontal(|ui| {
            let selected = self.selected.and_then(|id| app.table.entry(id));
            let Some(entry) = selected else {
                ui.label(theme::muted(
                    "单击选择，双击编辑，右键管理。Ctrl 追加选择，Shift 连选",
                ));
                return;
            };
            ui.label(theme::muted(format!("#{}", entry.id)));
            let one = self.multi.len() == 1;
            bar_button(ui, one, "编辑", Action::Edit(entry.id), action);
            if one && entry.value_type.is_none() {
                bar_button(
                    ui,
                    true,
                    "添加子项",
                    Action::New(Some(entry.id), false),
                    action,
                );
                bar_button(
                    ui,
                    true,
                    "添加子组",
                    Action::New(Some(entry.id), true),
                    action,
                );
                bar_button(ui, true, "删除", Action::Delete, action);
                return;
            }
            let writable = !entry.unresolved_type()
                && app.can_apply_patches()
                && (!one
                    || app.snapshot().is_some_and(|image| {
                        app.table
                            .resolve(entry.id, image, self.pointer_width, &self.modules)
                            .ok()
                            .zip(entry.value_type)
                            .is_some_and(|(address, ty)| app.can_write_range(address, ty.width()))
                    }));
            if one && entry.unresolved_custom() {
                ui.colored_label(
                    theme::AMBER,
                    "请编辑条目并绑定数值格式，绑定前禁止读写、冻结和热键。",
                );
                if ui.button("编辑条目").clicked() {
                    *action = Some(Action::Edit(entry.id));
                }
                return;
            }
            if one && entry.metadata.unresolved_code_page {
                ui.colored_label(
                    theme::AMBER,
                    "此 CT 未指定代码页。请编辑条目，选择实际字符编码后再读写。",
                );
                return;
            }
            let list = one
                .then(|| app.table.dropdown(entry.id).ok().flatten())
                .flatten();
            if let Some(list) = list {
                egui::ComboBox::from_id_salt(("watch-enum", entry.id))
                    .width(110.0)
                    .selected_text("选择列表项")
                    .show_ui(ui, |ui| {
                        for item in list.items.iter().filter(|i| i.value != "*") {
                            let label = format!(
                                "{} · {}",
                                theme::preview(&item.value, 30),
                                theme::preview(&item.label, 60)
                            );
                            ui.selectable_value(&mut self.value_input, item.value.clone(), label);
                        }
                    });
            }
            let width = (ui.available_width() - 535.0).clamp(90.0, 350.0);
            let field = ui.add_enabled(
                !list.is_some_and(|l| l.read_only),
                egui::TextEdit::singleline(&mut self.value_input)
                    .hint_text("输入数值或文本")
                    .desired_width(width)
                    .char_limit(MAX_TABLE_CELL_BYTES * 3),
            );
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            bar_button(
                ui,
                one && app.snapshot().is_some(),
                "读取当前值",
                Action::Read,
                action,
            );
            let write = if one { "写入数值" } else { "批量写入" };
            if ui.add_enabled(writable, egui::Button::new(write)).clicked() || writable && enter {
                *action = Some(Action::Write);
            }
            egui::ComboBox::from_id_salt("freeze-mode")
                .width(64.0)
                .selected_text(self.freeze_mode.label())
                .show_ui(ui, |ui| {
                    for mode in [
                        FreezeMode::Exact,
                        FreezeMode::AllowIncrease,
                        FreezeMode::AllowDecrease,
                    ] {
                        ui.selectable_value(&mut self.freeze_mode, mode, mode.label());
                    }
                });
            let locked = self.multi.iter().all(|&id| self.frozen.mode(id).is_some());
            if ui
                .add_enabled(
                    locked || writable,
                    egui::Button::new(if locked {
                        "解除冻结"
                    } else if one {
                        "冻结当前值"
                    } else {
                        "批量冻结"
                    }),
                )
                .clicked()
            {
                *action = Some(self.toggle(self.multi.clone()));
            }
            if ui.available_width() > 80.0 {
                bar_button(
                    ui,
                    one && app.snapshot().is_some(),
                    "查看内存",
                    Action::Jump,
                    action,
                );
            }
            if ui.available_width() > 55.0 {
                bar_button(ui, one, "热键", Action::Hotkeys(entry.id), action);
            }
            if ui.available_width() > 50.0 {
                bar_button(ui, true, "删除", Action::Delete, action);
            }
        });
    }

    fn information(&self, ui: &mut egui::Ui, app: &Studio, visible: usize) {
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!(
                "显示 {visible} 项    {} 位指针    {} 个符号    已暂存 {} 项",
                self.pointer_width * 8,
                app.table.symbols.len(),
                self.checkpoint.len()
            )));
            if app.table.protected_source().is_some() {
                ui.colored_label(theme::AMBER, "部分内容未导入，请另存为新 CT");
            } else if let Some(message) = self
                .freeze_report
                .as_ref()
                .or_else(|| self.freeze_errors.values().next())
            {
                feedback(ui, &theme::preview(message, 48));
            } else if !self.armed.is_empty() {
                ui.colored_label(theme::ACCENT, "热键仅在本窗口聚焦且未编辑文本时有效");
            }
        });
    }
}
