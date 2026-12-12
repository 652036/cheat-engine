use std::collections::{BTreeMap, BTreeSet};

use ce_core::{
    Address, Error, Kind, MAX_POINTER_OFFSETS, MAX_TABLE_CELL_BYTES, MAX_TABLE_DEPTH, ModuleMap,
    Patch, Snapshot, Table, TableEntry, ValueType, parse_address, parse_address_offset,
};
use eframe::egui;

use crate::{FileTask, Studio, theme};

use super::{TypeInput, feedback, kind_label, signed_hex};

const ROW_HEIGHT: f32 = 29.0;
const MAX_FREEZES: usize = 64;

pub(super) struct WatchView {
    selected: Option<u64>,
    scroll_to: Option<u64>,
    collapsed: BTreeSet<u64>,
    pub(super) pointer_width: usize,
    modules: ModuleMap,
    settings_open: bool,
    module_input: String,
    frozen: BTreeMap<u64, String>,
    freeze_errors: BTreeMap<u64, String>,
    freeze_report: Option<String>,
    value_input: String,
    value_error: Option<String>,
    entry_draft: Option<EntryDraft>,
    delete_id: Option<u64>,
}

impl Default for WatchView {
    fn default() -> Self {
        Self {
            selected: None,
            scroll_to: None,
            collapsed: BTreeSet::new(),
            pointer_width: 8,
            modules: ModuleMap::new(),
            settings_open: false,
            module_input: String::new(),
            frozen: BTreeMap::new(),
            freeze_errors: BTreeMap::new(),
            freeze_report: None,
            value_input: String::new(),
            value_error: None,
            entry_draft: None,
            delete_id: None,
        }
    }
}

impl Studio {
    pub(crate) fn has_table_freezes(&self) -> bool {
        !self.views.table.frozen.is_empty()
    }

    pub(crate) fn add_scan_entry(&mut self, address: u64, ty: ValueType, show_hex: bool) {
        let ty = if ty.kind() == Kind::Group {
            // An ordered scan match can be watched as its fixed bytes in a CT file.
            match ValueType::new(Kind::Bytes, ty.width()) {
                Ok(ty) => ty,
                Err(error) => {
                    self.error(error);
                    return;
                }
            }
        } else {
            ty
        };
        self.push_watch_entry(
            format!("地址 {address:X}"),
            Address::absolute(address),
            ty,
            show_hex,
        );
    }

    pub(super) fn add_pointer_entry(&mut self, address: Address, ty: ValueType) {
        self.push_watch_entry(
            format!("指针 · {} 层", address.offsets.len()),
            address,
            ty,
            false,
        );
    }

    fn push_watch_entry(
        &mut self,
        description: String,
        address: Address,
        ty: ValueType,
        show_hex: bool,
    ) {
        if self.file_job.is_some() {
            self.error("文件操作完成后即可添加条目");
            return;
        }
        if ty.width() > MAX_TABLE_CELL_BYTES {
            self.error("单个地址表数值超出 64 KiB 上限");
            return;
        }
        match self.table.next_id() {
            Ok(id) => {
                self.table.entries.push(TableEntry {
                    id,
                    description,
                    address: Some(address),
                    value_type: Some(ty),
                    show_hex,
                    ..TableEntry::default()
                });
                self.views.table.select(id, true);
                self.mark_table_dirty();
                self.notice("已添加到地址表");
            }
            Err(error) => self.error(error),
        }
    }

    pub(crate) fn table_view(&mut self, ui: &mut egui::Ui) {
        let image = self.editor.as_ref().map(|editor| editor.image().clone());
        let mut action = None;
        let mut state = std::mem::take(&mut self.views.table);
        let table = &self.table;
        egui::ScrollArea::vertical()
            .id_salt("watch_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        theme::section(ui, "地址表");
                        if theme::primary(ui, "新增条目").clicked() {
                            state.entry_draft =
                                Some(EntryDraft::new(None, image.as_ref().map(Snapshot::base)));
                        }
                        if theme::quiet(ui, "导入 CT").clicked() {
                            action = Some(WatchAction::Import);
                        }
                        if ui
                            .add_enabled(!table.entries.is_empty(), egui::Button::new("导出 CT"))
                            .clicked()
                        {
                            action = Some(WatchAction::Export);
                        }
                        ui.separator();
                        if ui
                            .selectable_label(state.settings_open, "解析设置")
                            .clicked()
                        {
                            state.settings_open = !state.settings_open;
                        }
                        ui.label(theme::muted(format!("{} 位指针", state.pointer_width * 8)));
                        if !state.frozen.is_empty() {
                            ui.label(
                                egui::RichText::new(format!("已冻结 {} 项", state.frozen.len()))
                                    .color(theme::ACCENT),
                            );
                            if theme::quiet(ui, "全部解冻").clicked() {
                                state.clear_freezes();
                            }
                        }
                    });
                    if state.settings_open {
                        ui.separator();
                        state.settings(ui);
                    }
                });
                ui.add_space(8.0);
                state.list(ui, table, image.as_ref());
                if let Some(id) = state.selected
                    && let Some(entry) = table.entry(id)
                {
                    ui.add_space(8.0);
                    let writable = |address, len| self.can_write_range(address, len);
                    let entry_action = state.details(
                        ui,
                        entry,
                        table,
                        image.as_ref(),
                        writable,
                        self.live.is_some(),
                    );
                    if entry_action.is_some() {
                        action = entry_action;
                    }
                }
            });

        if self.file_job.is_none()
            && let Some(draft) = state.entry_draft.as_mut()
        {
            match draft.window(ui.ctx()) {
                DraftResult::KeepOpen => {}
                DraftResult::Cancel => state.entry_draft = None,
                DraftResult::Save(entry) => action = Some(WatchAction::SaveDraft(entry)),
            }
        }
        if self.file_job.is_none()
            && let Some(id) = state.delete_id
        {
            let title = table
                .entry(id)
                .map(|entry| entry.description.as_str())
                .unwrap_or_default();
            let title = theme::preview(title, 128);
            let mut open = true;
            egui::Window::new("删除地址条目")
                .id(egui::Id::new("watch_delete"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(format!("删除「{title}」及其子条目？"));
                    ui.horizontal(|ui| {
                        if theme::quiet(ui, "取消").clicked() {
                            state.delete_id = None;
                        }
                        if theme::primary(ui, "删除").clicked() {
                            action = Some(WatchAction::Delete(id));
                        }
                    });
                });
            if !open {
                state.delete_id = None;
            }
        }

        self.views.table = state;
        match action {
            Some(WatchAction::Import) => self.open_file_dialog(FileTask::ImportTable),
            Some(WatchAction::Export) => self.open_file_dialog(FileTask::ExportTable),
            Some(WatchAction::OpenMemory(address)) => self.open_memory_at(address),
            Some(WatchAction::SaveDraft(entry)) => self.save_watch_draft(entry),
            Some(WatchAction::Delete(id)) => self.delete_watch_entry(id),
            Some(WatchAction::Write { id, patch }) => match self.apply_patches(vec![patch]) {
                Ok(changed) => {
                    let state = &mut self.views.table;
                    if let Some(frozen) = state.frozen.get_mut(&id) {
                        frozen.clone_from(&state.value_input);
                    }
                    state.value_error = None;
                    if self.live.is_none() {
                        self.notice(if changed {
                            "地址表数值已修改"
                        } else {
                            "数值与当前快照一致"
                        });
                    }
                }
                Err(error) => self.views.table.value_error = Some(format!("写入失败：{error}")),
            },
            None => {}
        }
    }

    fn save_watch_draft(&mut self, mut entry: TableEntry) {
        let Some(draft) = self.views.table.entry_draft.as_ref() else {
            return;
        };
        let mut outdated = BTreeSet::new();
        let result = if let Some(id) = draft.id {
            self.table
                .entry_mut(id)
                .ok_or_else(|| Error::Invalid("地址条目已经移除".into()))
                .map(|old| {
                    if old.address != entry.address
                        || old.value_type != entry.value_type
                        || old.show_hex != entry.show_hex
                        || old.show_binary != entry.show_binary
                    {
                        subtree_ids(old, &mut outdated);
                    }
                    entry.id = id;
                    entry.children = std::mem::take(&mut old.children);
                    *old = entry;
                    id
                })
        } else {
            self.table.next_id().and_then(|id| {
                entry.id = id;
                if let Some(parent_id) = draft.parent {
                    if entry_depth(&self.table.entries, parent_id, 1)
                        .is_some_and(|depth| depth >= MAX_TABLE_DEPTH)
                    {
                        return Err(Error::Invalid(format!(
                            "地址表最多支持 {MAX_TABLE_DEPTH} 层子条目"
                        )));
                    }
                    let parent = self
                        .table
                        .entry_mut(parent_id)
                        .ok_or_else(|| Error::Invalid("父条目已经移除".into()))?;
                    parent.children.push(entry);
                    self.views.table.collapsed.remove(&parent.id);
                } else {
                    self.table.entries.push(entry);
                }
                Ok(id)
            })
        };
        match result {
            Ok(id) => {
                self.views.table.entry_draft = None;
                self.views
                    .table
                    .frozen
                    .retain(|id, _| !outdated.contains(id));
                self.views
                    .table
                    .freeze_errors
                    .retain(|id, _| !outdated.contains(id));
                self.views.table.select(id, true);
                self.mark_table_dirty();
                self.notice("地址条目已保存");
            }
            Err(error) => {
                if let Some(draft) = &mut self.views.table.entry_draft {
                    draft.error = Some(error.to_string());
                }
            }
        }
    }

    fn delete_watch_entry(&mut self, id: u64) {
        self.views.table.delete_id = None;
        if remove_entry(&mut self.table.entries, id) {
            self.views.table.selected = None;
            self.views.table.value_input.clear();
            self.views.table.value_error = None;
            self.views
                .table
                .frozen
                .retain(|&id, _| self.table.entry(id).is_some());
            self.views
                .table
                .freeze_errors
                .retain(|&id, _| self.table.entry(id).is_some());
            self.mark_table_dirty();
            self.notice("地址条目已删除");
        }
    }

    pub(crate) fn refresh_table_freezes(&mut self) {
        if !self.can_apply_patches() || self.views.table.frozen.is_empty() {
            return;
        }
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let image = editor.image();
        let mut state = std::mem::take(&mut self.views.table);
        state.freeze_errors.clear();
        let mut patches = Vec::new();
        let mut changed = BTreeSet::new();
        for (&id, value) in &state.frozen {
            match self
                .table
                .edit_patch(id, image, state.pointer_width, &state.modules, value)
            {
                Ok(patch) if self.can_write_range(patch.address, patch.bytes.len()) => {
                    if !self
                        .table
                        .read(id, image, state.pointer_width, &state.modules)
                        .is_ok_and(|current| current == *value)
                    {
                        changed.insert(id);
                    }
                    patches.push((id, patch));
                }
                Ok(_) => {
                    state.freeze_errors.insert(id, "目标范围暂不可写".into());
                }
                Err(error) => {
                    state.freeze_errors.insert(id, error.to_string());
                }
            }
        }
        let patches = remove_overlapping(patches, &mut state.freeze_errors)
            .into_iter()
            .filter_map(|(id, patch)| changed.contains(&id).then_some(patch))
            .collect::<Vec<_>>();
        self.views.table = state;
        if patches.is_empty() {
            self.views.table.freeze_report = None;
        } else {
            let result = self.apply_patches(patches);
            self.views.table.freeze_report =
                result.err().map(|error| format!("冻结写入失败：{error}"));
        }
    }
}

enum WatchAction {
    Import,
    Export,
    OpenMemory(u64),
    SaveDraft(TableEntry),
    Delete(u64),
    Write { id: u64, patch: Patch },
}

impl WatchView {
    pub(super) fn target_changed(&mut self) {
        self.clear_freezes();
        self.modules.clear();
        self.module_input.clear();
        self.value_input.clear();
        self.value_error = None;
        self.entry_draft = None;
        self.delete_id = None;
    }

    pub(super) fn clear_freezes(&mut self) {
        self.frozen.clear();
        self.freeze_errors.clear();
        self.freeze_report = None;
    }

    pub(super) fn table_changed(&mut self) {
        self.selected = None;
        self.scroll_to = None;
        self.collapsed.clear();
        self.value_input.clear();
        self.value_error = None;
        self.entry_draft = None;
        self.delete_id = None;
        self.clear_freezes();
    }

    fn select(&mut self, id: u64, scroll: bool) {
        self.selected = Some(id);
        if scroll {
            self.scroll_to = Some(id);
        }
        self.value_input.clear();
        self.value_error = None;
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("指针位宽");
            let reset = ui
                .selectable_value(&mut self.pointer_width, 4, "32 位")
                .changed();
            if ui
                .selectable_value(&mut self.pointer_width, 8, "64 位")
                .changed()
                || reset
            {
                self.clear_freezes();
            }
            ui.label(theme::muted("修改解析设置会取消冻结。"));
        });
        ui.horizontal_top(|ui| {
            ui.label("模块映射");
            ui.add(
                egui::TextEdit::multiline(&mut self.module_input)
                    .desired_width(300.0)
                    .desired_rows(2)
                    .hint_text("每行一个，例如 demo.exe=10000000")
                    .char_limit(8192),
            );
            if theme::quiet(ui, "应用映射").clicked() {
                match parse_modules(&self.module_input) {
                    Ok(modules) => {
                        self.modules = modules;
                        self.clear_freezes();
                        self.value_error = None;
                    }
                    Err(error) => self.value_error = Some(error.to_string()),
                }
            }
            ui.label(theme::muted(format!(
                "已加载 {} 个模块",
                self.modules.len()
            )));
        });
        if let Some(error) = &self.value_error {
            feedback(ui, error);
        }
    }

    fn list(&mut self, ui: &mut egui::Ui, table: &Table, image: Option<&Snapshot>) {
        let mut selected = None;
        let mut collapse = None;
        let mut edit = None;
        let mut rows = Vec::new();
        visible_entries(&table.entries, &self.collapsed, 0, &mut rows);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if rows.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    theme::section(ui, "地址表为空");
                    ui.label(theme::muted(
                        "手动添加条目、从扫描结果添加，或导入已有的 CT 文件。",
                    ));
                });
                ui.add_space(24.0);
                return;
            }
            let widths = WatchWidths::new(ui.available_width(), ui.spacing().item_spacing.x);
            ui.horizontal(|ui| {
                table_cell(ui, widths.description, theme::muted("描述"), false);
                table_cell(ui, widths.address, theme::muted("地址 / 指针路径"), false);
                table_cell(ui, widths.kind, theme::muted("数据类型"), false);
                table_cell(ui, widths.value, theme::muted("当前值"), false);
                table_cell(ui, widths.state, theme::muted("状态"), false);
            });
            ui.separator();
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("watch_rows")
                .max_height(352.0)
                .auto_shrink([false, true]);
            if let Some(id) = self.scroll_to.take()
                && let Some(index) = rows.iter().position(|(entry, _, _)| entry.id == id)
            {
                let y =
                    (index.saturating_sub(2)) as f32 * (ROW_HEIGHT + ui.spacing().item_spacing.y);
                scroll = scroll.vertical_scroll_offset(y);
            }
            scroll.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                for index in range {
                    let (entry, depth, parent) = rows[index];
                    let active = self.selected == Some(entry.id);
                    let bg = if active {
                        theme::SOFT
                    } else if index % 2 == 1 {
                        theme::PAPER
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    egui::Frame::new().fill(bg).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let indent = (depth.min(10) as f32) * 10.0;
                            let description = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(widths.description, ROW_HEIGHT),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add_space(indent + 3.0);
                                        if !entry.children.is_empty() {
                                            let marker = if self.collapsed.contains(&entry.id) {
                                                "▸"
                                            } else {
                                                "▾"
                                            };
                                            if ui
                                                .add_sized(
                                                    [14.0, 24.0],
                                                    egui::Button::new(marker).frame(false),
                                                )
                                                .on_hover_text("展开或收起子条目")
                                                .clicked()
                                            {
                                                collapse = Some(entry.id);
                                            }
                                        } else {
                                            ui.add_space(14.0 + ui.spacing().item_spacing.x);
                                        }
                                        let text = if entry.description.is_empty() {
                                            "未命名条目"
                                        } else {
                                            &entry.description
                                        };
                                        let preview = theme::preview(text, 160);
                                        let response = table_cell(
                                            ui,
                                            ui.available_width(),
                                            egui::RichText::new(preview.as_ref()),
                                            true,
                                        )
                                        .on_hover_text(preview.as_ref());
                                        response.context_menu(|ui| {
                                            if ui.button("复制描述").clicked() {
                                                ui.ctx().copy_text(text.into());
                                                ui.close();
                                            }
                                        });
                                        response
                                    },
                                )
                                .inner;
                            let address = entry
                                .address
                                .as_ref()
                                .map(ToString::to_string)
                                .unwrap_or_else(|| "—".into());
                            let address_preview = theme::preview(&address, 160);
                            let address_response = table_cell(
                                ui,
                                widths.address,
                                theme::mono(address_preview.as_ref()),
                                true,
                            )
                            .on_hover_text(address_preview.as_ref());
                            address_response.context_menu(|ui| {
                                if ui.button("复制完整路径").clicked() {
                                    ui.ctx().copy_text(address.clone());
                                    ui.close();
                                }
                            });
                            table_cell(
                                ui,
                                widths.kind,
                                theme::muted(
                                    entry.value_type.map_or("分组", |ty| kind_label(ty.kind())),
                                ),
                                false,
                            );
                            let value = Self::preview(
                                table,
                                entry,
                                image,
                                self.pointer_width,
                                &self.modules,
                            );
                            let value_response = match value {
                                Ok(value) => {
                                    let preview = theme::preview(&value, 120);
                                    table_cell(
                                        ui,
                                        widths.value,
                                        theme::mono(preview.as_ref()),
                                        true,
                                    )
                                    .on_hover_text(preview.as_ref())
                                }
                                Err(error) => {
                                    table_cell(ui, widths.value, theme::muted("无法读取"), true)
                                        .on_hover_text(error.to_string())
                                }
                            };
                            if let Some(image) = image
                                && entry.value_type.is_some()
                            {
                                value_response.context_menu(|ui| {
                                    if ui.button("复制完整值").clicked() {
                                        match table.read(
                                            entry.id,
                                            image,
                                            self.pointer_width,
                                            &self.modules,
                                        ) {
                                            Ok(value) => ui.ctx().copy_text(value),
                                            Err(error) => {
                                                self.value_error =
                                                    Some(format!("读取失败：{error}"))
                                            }
                                        }
                                        ui.close();
                                    }
                                });
                            }
                            let (state, color) = if self.freeze_errors.contains_key(&entry.id) {
                                ("冻结异常", theme::ERROR)
                            } else if self.frozen.contains_key(&entry.id) {
                                ("冻结", theme::ACCENT)
                            } else {
                                ("—", theme::MUTED)
                            };
                            table_cell(
                                ui,
                                widths.state,
                                egui::RichText::new(state).color(color),
                                false,
                            );
                            if description.clicked()
                                || address_response.clicked()
                                || value_response.clicked()
                            {
                                selected = Some(entry.id);
                            }
                            if description.double_clicked() || address_response.double_clicked() {
                                edit = Some(EntryDraft::edit(entry, parent));
                            }
                            if value_response.double_clicked() {
                                selected = Some(entry.id);
                                ui.memory_mut(|memory| {
                                    memory.request_focus(egui::Id::new("watch_new_value"))
                                });
                            }
                        });
                    });
                }
            });
        });
        if let Some(id) = collapse
            && !self.collapsed.insert(id)
        {
            self.collapsed.remove(&id);
        }
        if let Some(id) = selected
            && self.selected != Some(id)
        {
            self.select(id, false);
        }
        if edit.is_some() {
            self.entry_draft = edit;
        }
    }

    fn preview(
        table: &Table,
        entry: &TableEntry,
        image: Option<&Snapshot>,
        width: usize,
        modules: &ModuleMap,
    ) -> ce_core::Result<String> {
        let Some((image, ty)) = image.zip(entry.value_type) else {
            return Ok("—".into());
        };
        if ty.width() <= 256 {
            return table.read(entry.id, image, width, modules);
        }
        let address = table.resolve(entry.id, image, width, modules)?;
        image.read(address, ty.width())?;
        Ok(format!("{} 字节", ty.width()))
    }

    fn details(
        &mut self,
        ui: &mut egui::Ui,
        entry: &TableEntry,
        table: &Table,
        image: Option<&Snapshot>,
        can_write: impl Fn(u64, usize) -> bool,
        live: bool,
    ) -> Option<WatchAction> {
        let id = entry.id;
        let mut action = None;
        let located =
            image.map(|image| table.resolve(id, image, self.pointer_width, &self.modules));
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let title = if entry.description.is_empty() {
                    "所选条目"
                } else {
                    &entry.description
                };
                let preview = theme::preview(title, 100);
                let head = theme::heading(preview.as_ref(), 18.0);
                let width =
                    (entry.description.chars().take(24).count() as f32 * 18.0).clamp(80.0, 250.0);
                ui.add_sized([width, ROW_HEIGHT], egui::Label::new(head).truncate())
                    .on_hover_text(preview.as_ref());
                if theme::quiet(ui, "编辑条目").clicked() {
                    self.entry_draft = Some(EntryDraft::edit(entry, parent_id(&table.entries, id)));
                }
                if theme::quiet(ui, "新增子条目").clicked() {
                    self.entry_draft = Some(EntryDraft::new(Some(id), image.map(Snapshot::base)));
                }
                if theme::quiet(ui, "删除").clicked() {
                    self.delete_id = Some(id);
                }
                if let Some(Ok(address)) = located.as_ref() {
                    ui.separator();
                    ui.label(theme::mono(format!("{address:016X}")));
                    if image.is_some_and(|image| image.offset(*address).is_ok())
                        && theme::quiet(ui, "转到内存").clicked()
                    {
                        action = Some(WatchAction::OpenMemory(*address));
                    }
                }
            });
            if let Some(ty) = entry.value_type {
                if let Some(image) = image {
                    let can_edit =
                        matches!(&located, Some(Ok(address)) if can_write(*address, ty.width()));
                    if let Some(write) = self.edit_value(ui, id, table, image, can_edit, live) {
                        action = Some(write);
                    }
                } else {
                    ui.label(theme::muted("打开快照后即可读取和修改该值。"));
                }
            }
            if let Some(error) = self.freeze_errors.get(&id) {
                feedback(ui, &format!("冻结异常：{error}"));
            }
            if let Some(error) = self.freeze_report.as_ref().or(self.value_error.as_ref()) {
                feedback(ui, error);
            }
        });
        action
    }

    fn edit_value(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        table: &Table,
        image: &Snapshot,
        can_edit: bool,
        live: bool,
    ) -> Option<WatchAction> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("新值");
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.value_input)
                    .id(egui::Id::new("watch_new_value"))
                    .desired_width(200.0)
                    .hint_text("输入数值或文本")
                    .char_limit(3_145_728),
            );
            if theme::quiet(ui, "读取当前值").clicked() {
                match table.read(id, image, self.pointer_width, &self.modules) {
                    Ok(value) => {
                        self.value_input = value;
                        self.value_error = None;
                    }
                    Err(error) => self.value_error = Some(format!("读取失败：{error}")),
                }
            }
            let can_write = can_edit && !(live && self.frozen.contains_key(&id));
            if ui
                .add_enabled(can_write, egui::Button::new("写入数值"))
                .on_disabled_hover_text(
                    "值的完整范围须可写。协作缓冲区中已冻结的值可在解冻后编辑。",
                )
                .clicked()
                || (can_write
                    && input.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                match table.edit_patch(
                    id,
                    image,
                    self.pointer_width,
                    &self.modules,
                    &self.value_input,
                ) {
                    Ok(patch) => action = Some(WatchAction::Write { id, patch }),
                    Err(error) => self.value_error = Some(format!("无法写入：{error}")),
                }
            }
            ui.separator();
            if self.frozen.contains_key(&id) {
                if theme::quiet(ui, "解冻").clicked() {
                    self.frozen.remove(&id);
                    self.freeze_errors.remove(&id);
                    self.freeze_report = None;
                }
            } else if ui
                .add_enabled(
                    can_edit && self.frozen.len() < MAX_FREEZES,
                    egui::Button::new("冻结当前值"),
                )
                .on_hover_text(
                    "定期恢复当前值，直至解冻或替换快照。冻结状态仅在本次打开的视图中生效。",
                )
                .clicked()
            {
                let value = table
                    .read(id, image, self.pointer_width, &self.modules)
                    .and_then(|value| {
                        table.edit_patch(id, image, self.pointer_width, &self.modules, &value)?;
                        Ok(value)
                    });
                match value {
                    Ok(value) => {
                        self.frozen.insert(id, value);
                        self.value_error = None;
                    }
                    Err(error) => self.value_error = Some(format!("无法冻结：{error}")),
                }
            }
        });
        action
    }
}

struct WatchWidths {
    description: f32,
    address: f32,
    kind: f32,
    value: f32,
    state: f32,
}

impl WatchWidths {
    fn new(available: f32, gap: f32) -> Self {
        let remaining = (available - 244.0 - 4.0 * gap).max(240.0);
        Self {
            description: remaining * 0.52,
            address: remaining * 0.48,
            kind: 112.0,
            value: 79.0,
            state: 53.0,
        }
    }
}

fn table_cell(
    ui: &mut egui::Ui,
    width: f32,
    text: egui::RichText,
    clickable: bool,
) -> egui::Response {
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    ui.add_sized(
        [width, ROW_HEIGHT],
        egui::Label::new(text).truncate().sense(sense),
    )
}

fn visible_entries<'a>(
    entries: &'a [TableEntry],
    collapsed: &BTreeSet<u64>,
    depth: usize,
    rows: &mut Vec<(&'a TableEntry, usize, Option<u64>)>,
) {
    fn visit<'a>(
        entries: &'a [TableEntry],
        collapsed: &BTreeSet<u64>,
        depth: usize,
        parent: Option<u64>,
        rows: &mut Vec<(&'a TableEntry, usize, Option<u64>)>,
    ) {
        for entry in entries {
            rows.push((entry, depth, parent));
            if !collapsed.contains(&entry.id) {
                visit(&entry.children, collapsed, depth + 1, Some(entry.id), rows);
            }
        }
    }
    visit(entries, collapsed, depth, None, rows);
}

fn parent_id(entries: &[TableEntry], id: u64) -> Option<u64> {
    for entry in entries {
        if entry.children.iter().any(|child| child.id == id) {
            return Some(entry.id);
        }
        if let Some(parent) = parent_id(&entry.children, id) {
            return Some(parent);
        }
    }
    None
}

fn entry_depth(entries: &[TableEntry], id: u64, depth: usize) -> Option<usize> {
    for entry in entries {
        if entry.id == id {
            return Some(depth);
        }
        if let Some(depth) = entry_depth(&entry.children, id, depth + 1) {
            return Some(depth);
        }
    }
    None
}

fn subtree_ids(entry: &TableEntry, ids: &mut BTreeSet<u64>) {
    ids.insert(entry.id);
    for child in &entry.children {
        subtree_ids(child, ids);
    }
}

fn remove_entry(entries: &mut Vec<TableEntry>, id: u64) -> bool {
    if let Some(index) = entries.iter().position(|entry| entry.id == id) {
        entries.remove(index);
        return true;
    }
    entries
        .iter_mut()
        .any(|entry| remove_entry(&mut entry.children, id))
}

fn parse_modules(input: &str) -> ce_core::Result<ModuleMap> {
    let mut modules = ModuleMap::new();
    let mut names = BTreeSet::new();
    for (index, line) in input.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (name, address) = line
            .rsplit_once('=')
            .ok_or_else(|| Error::Invalid(format!("第 {} 行需要使用 模块名=地址", index + 1)))?;
        let name = name.trim();
        if name.is_empty() || !names.insert(name.to_lowercase()) {
            return Err(Error::Invalid(format!(
                "第 {} 行的模块名为空或重复",
                index + 1
            )));
        }
        let address = parse_address(address)
            .map_err(|error| Error::Invalid(format!("第 {} 行地址无效：{error}", index + 1)))?;
        modules.insert(name.into(), address);
    }
    Ok(modules)
}

fn remove_overlapping(
    mut patches: Vec<(u64, Patch)>,
    errors: &mut BTreeMap<u64, String>,
) -> Vec<(u64, Patch)> {
    patches.sort_by_key(|(_, patch)| patch.address);
    for (index, (id, patch)) in patches.iter().enumerate() {
        let end = patch.address as u128 + patch.bytes.len() as u128;
        for (other_id, _) in patches[index + 1..]
            .iter()
            .take_while(|(_, other)| (other.address as u128) < end)
        {
            errors.insert(*id, format!("写入范围与条目 #{other_id} 重叠"));
            errors.insert(*other_id, format!("写入范围与条目 #{id} 重叠"));
        }
    }
    patches.retain(|(id, _)| !errors.contains_key(id));
    patches
}

enum DraftResult {
    KeepOpen,
    Cancel,
    Save(TableEntry),
}

struct EntryDraft {
    id: Option<u64>,
    parent: Option<u64>,
    description: String,
    address: String,
    offsets: String,
    ty: TypeInput,
    show_hex: bool,
    show_binary: bool,
    error: Option<String>,
}

impl EntryDraft {
    fn new(parent: Option<u64>, base: Option<u64>) -> Self {
        Self {
            id: None,
            parent,
            description: String::new(),
            address: base
                .map(|address| format!("{address:X}"))
                .unwrap_or_default(),
            offsets: String::new(),
            ty: TypeInput::default(),
            show_hex: false,
            show_binary: false,
            error: None,
        }
    }

    fn edit(entry: &TableEntry, parent: Option<u64>) -> Self {
        let mut draft = Self::new(parent, None);
        draft.id = Some(entry.id);
        draft.description.clone_from(&entry.description);
        draft.show_hex = entry.show_hex;
        draft.show_binary = entry.show_binary;
        draft.ty = entry
            .value_type
            .map(TypeInput::from)
            .unwrap_or_else(|| TypeInput {
                kind: Kind::Group,
                ..TypeInput::default()
            });
        if let Some(address) = &entry.address {
            draft.address = address.base_expression();
            draft.offsets = address
                .offsets
                .iter()
                .copied()
                .map(signed_hex)
                .collect::<Vec<_>>()
                .join(" ");
        }
        draft
    }

    fn window(&mut self, ctx: &egui::Context) -> DraftResult {
        let mut open = true;
        let mut result = DraftResult::KeepOpen;
        egui::Window::new(if self.id.is_some() {
            "编辑地址条目"
        } else {
            "新增地址条目"
        })
        .id(egui::Id::new("watch_entry_draft"))
        .open(&mut open)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .default_width(450.0)
        .show(ctx, |ui| {
            ui.set_min_width(386.0);
            if let Some(parent) = self.parent {
                ui.label(theme::muted(format!("父条目 #{parent}")));
            }
            egui::Grid::new("watch_entry_fields")
                .spacing([10.0, 10.0])
                .show(ui, |ui| {
                    ui.label("描述");
                    ui.add_sized(
                        [286.0, 26.0],
                        egui::TextEdit::singleline(&mut self.description)
                            .desired_width(286.0)
                            .char_limit(MAX_TABLE_CELL_BYTES)
                            .hint_text("例如 玩家生命值"),
                    );
                    ui.end_row();
                    ui.label("数据类型");
                    ui.horizontal(|ui| self.ty.ui(ui, "watch_edit_type", true));
                    ui.end_row();
                    ui.label("基地址");
                    ui.add_sized(
                        [286.0, 25.0],
                        egui::TextEdit::singleline(&mut self.address)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(286.0)
                            .hint_text("例如 400000、\"demo.exe\"+20 或 +08")
                            .char_limit(1024),
                    );
                    ui.end_row();
                    ui.label("指针偏移");
                    ui.add_sized(
                        [286.0, 25.0],
                        egui::TextEdit::singleline(&mut self.offsets)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(286.0)
                            .hint_text("按解引用顺序，例如 +10 -08 +20")
                            .char_limit(1024),
                    );
                    ui.end_row();
                    if self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits {
                        ui.label("显示格式");
                        ui.horizontal(|ui| {
                            let hex_label = if self.ty.kind.is_float() {
                                "十六进制位模式"
                            } else {
                                "十六进制"
                            };
                            if ui.checkbox(&mut self.show_hex, hex_label).changed() && self.show_hex
                            {
                                self.show_binary = false;
                            }
                            if self.ty.kind == Kind::Bits
                                && ui.checkbox(&mut self.show_binary, "二进制").changed()
                                && self.show_binary
                            {
                                self.show_hex = false;
                            }
                        });
                        ui.end_row();
                    }
                });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::quiet(ui, "取消").clicked() {
                    result = DraftResult::Cancel;
                }
                if theme::primary(ui, "保存条目").clicked() {
                    match self.entry() {
                        Ok(entry) => result = DraftResult::Save(entry),
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            });
        });
        if open { result } else { DraftResult::Cancel }
    }

    fn entry(&self) -> ce_core::Result<TableEntry> {
        if self.description.len() > MAX_TABLE_CELL_BYTES {
            return Err(Error::Invalid("描述超出 64 KiB 上限".into()));
        }
        let is_group = self.ty.kind == Kind::Group;
        let address =
            if is_group && self.address.trim().is_empty() && self.offsets.trim().is_empty() {
                None
            } else {
                let mut address = Address::parse(&self.address)?;
                let offsets = self
                    .offsets
                    .split(|character: char| character.is_whitespace() || character == ',')
                    .filter(|offset| !offset.is_empty())
                    .map(parse_address_offset)
                    .collect::<ce_core::Result<Vec<_>>>()?;
                if offsets.len() > MAX_POINTER_OFFSETS {
                    return Err(Error::Invalid(format!(
                        "一条指针路径最多支持 {MAX_POINTER_OFFSETS} 个偏移"
                    )));
                }
                if self.parent.is_none() && matches!(address.base, ce_core::AddressBase::Parent(_))
                {
                    return Err(Error::Invalid("父级相对地址需要一个父条目".into()));
                }
                address.offsets = offsets;
                Some(address)
            };
        let value_type = (!is_group).then(|| self.ty.value_type()).transpose()?;
        if value_type.is_some_and(|ty| ty.width() > MAX_TABLE_CELL_BYTES) {
            return Err(Error::Invalid("单个地址表数值超出 64 KiB 上限".into()));
        }
        let show_hex = self.show_hex && (self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits);
        let show_binary = self.show_binary && self.ty.kind == Kind::Bits;
        Ok(TableEntry {
            description: self.description.clone(),
            address,
            value_type,
            show_hex,
            show_binary,
            ..TableEntry::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{EntryDraft, parse_modules, remove_overlapping};
    use ce_core::{Address, AddressBase, Kind, Patch, TableEntry, ValueType};
    use std::collections::BTreeMap;

    #[test]
    fn nested_entries_can_use_a_signed_parent_offset_and_pointer_path() {
        let mut draft = EntryDraft::new(Some(1), None);
        draft.address = "-20".into();
        draft.offsets = "+10, -08 +20".into();
        let address = draft.entry().unwrap().address.unwrap();
        assert!(matches!(address.base, AddressBase::Parent(-32)));
        assert_eq!(address.offsets, [16, -8, 32]);
        draft.parent = None;
        assert!(draft.entry().is_err());
    }

    #[test]
    fn module_names_are_unique_and_addresses_are_hexadecimal() {
        let modules = parse_modules(" demo.exe=1000\nlib=a0").unwrap();
        assert_eq!(modules["demo.exe"], 0x1000);
        assert!(parse_modules("a=8\nA=9").is_err());
    }

    #[test]
    fn editing_a_float_entry_preserves_its_hexadecimal_bit_format() {
        let entry = TableEntry {
            address: Some(Address::absolute(0x1000)),
            value_type: Some(ValueType::new(Kind::F32, 1).unwrap()),
            show_hex: true,
            ..TableEntry::default()
        };
        let rebuilt = EntryDraft::edit(&entry, None).entry().unwrap();
        assert_eq!(rebuilt.value_type, entry.value_type);
        assert!(rebuilt.show_hex);
    }

    #[test]
    fn overlap_in_freezes_preserves_unrelated_patches() {
        let mut errors = BTreeMap::new();
        let patches = remove_overlapping(
            vec![
                (
                    3,
                    Patch {
                        address: u64::MAX,
                        bytes: vec![5],
                    },
                ),
                (
                    1,
                    Patch {
                        address: 1,
                        bytes: vec![0, 1],
                    },
                ),
                (
                    2,
                    Patch {
                        address: 2,
                        bytes: vec![2, 3],
                    },
                ),
            ],
            &mut errors,
        );
        assert_eq!(errors.keys().copied().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].1.address, u64::MAX);
    }
}
