use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

use ce_core::{
    Error, Kind, MAX_STRUCTURE_FIELD_BYTES, MAX_STRUCTURE_FIELDS, Snapshot, StructureField,
    StructureImport, StructureLayout, parse_address, parse_address_offset, read_structure,
};
use eframe::egui;

use crate::theme;

use super::super::{TypeInput, feedback, hex_field, kind_label, signed_hex};
use super::{ROW_HEIGHT, cell, labels, striped};

#[derive(Default)]
pub(super) struct StructureView {
    base: String,
    fields: Vec<StructureField>,
    selected: Option<usize>,
    draft: Option<StructureDraft>,
    name: String,
    source: Option<PathBuf>,
    dirty: bool,
    warnings: Vec<String>,
    warnings_open: bool,
    pending: Option<PendingImport>,
    job: Option<mpsc::Receiver<ce_core::Result<StructureEvent>>>,
    error: Option<String>,
}

struct PendingImport {
    path: PathBuf,
    import: StructureImport,
    selected: Option<usize>,
}

pub(super) enum StructureAction {
    Jump(u64),
    Import,
    Export,
}

pub(super) enum StructureEvent {
    Loaded(PathBuf, StructureImport),
    Saved(PathBuf, StructureLayout),
    Overwrite(PathBuf),
    Failed(Error),
}

#[derive(Default)]
struct StructureDraft {
    index: Option<usize>,
    name: String,
    offset: String,
    ty: TypeInput,
    show_hex: bool,
    error: Option<String>,
}

impl StructureView {
    pub(super) fn target_changed(&mut self) {
        self.base.clear();
        self.selected = None;
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty || self.draft.is_some()
    }

    pub(super) fn reading_or_writing(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn import_dialog_open(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn start_import(&mut self, path: PathBuf) {
        self.start(move || {
            StructureLayout::load(&path).map(|import| StructureEvent::Loaded(path, import))
        });
    }

    pub(super) fn start_save(&mut self, path: PathBuf, overwrite: bool) {
        let layout = self.layout();
        self.start(move || match layout.save(&path, overwrite) {
            Ok(()) => Ok(StructureEvent::Saved(path, layout)),
            Err(Error::Io(error))
                if !overwrite && error.kind() == std::io::ErrorKind::AlreadyExists =>
            {
                Ok(StructureEvent::Overwrite(path))
            }
            Err(error) => Err(error),
        });
    }

    fn layout(&self) -> StructureLayout {
        let name = if self.name.trim().is_empty() {
            "未命名结构"
        } else {
            self.name.as_str()
        };
        StructureLayout {
            name: name.into(),
            fields: self.fields.clone(),
        }
    }

    fn start(&mut self, run: impl FnOnce() -> ce_core::Result<StructureEvent> + Send + 'static) {
        if self.job.is_some() {
            return;
        }
        self.error = None;
        let (sender, receiver) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("ce-structure-file".into())
            .spawn(move || {
                let _ = sender.send(run());
            }) {
            Ok(_) => self.job = Some(receiver),
            Err(error) => self.error = Some(format!("无法启动结构文件操作：{error}")),
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) -> Option<StructureEvent> {
        let job = self.job.as_ref()?;
        let event = match job.try_recv() {
            Ok(Ok(event)) => event,
            Ok(Err(error)) => StructureEvent::Failed(error),
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
                return None;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                StructureEvent::Failed(Error::Invalid("结构文件任务意外停止".into()))
            }
        };
        self.job = None;
        Some(event)
    }

    pub(super) fn imported(&mut self, path: PathBuf, mut import: StructureImport) {
        if import.layouts.len() == 1 && !self.is_dirty() {
            if let Some(layout) = import.layouts.pop() {
                self.replace(path, layout, import.warnings);
            }
        } else if import.layouts.is_empty() {
            self.error = Some("文件中没有可导入的结构。".into());
            self.warnings = import.warnings;
            self.warnings_open = !self.warnings.is_empty();
        } else {
            let selected = (import.layouts.len() == 1).then_some(0);
            self.pending = Some(PendingImport {
                path,
                import,
                selected,
            });
        }
    }

    pub(super) fn saved(&mut self, path: PathBuf, layout: &StructureLayout) {
        if self.layout() == *layout {
            self.dirty = false;
            self.source = Some(path);
        }
    }

    pub(super) fn failed(&mut self, error: &Error) {
        self.error = Some(format!("结构文件操作失败：{error}"));
    }

    fn replace(&mut self, path: PathBuf, layout: StructureLayout, warnings: Vec<String>) {
        self.name = layout.name;
        self.fields = layout.fields;
        self.selected = None;
        self.draft = None;
        self.dirty = false;
        self.source = Some(path);
        self.warnings = warnings;
        self.warnings_open = false;
    }

    pub(super) fn view(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
    ) -> Option<StructureAction> {
        if self.base.is_empty()
            && let Some(image) = image
        {
            self.base = format!("{:X}", image.base());
        }
        let mut jump = None;
        let mut remove = None;
        let mut edit = None;
        let mut action = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "结构");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.name)
                            .desired_width(165.0)
                            .hint_text("结构名称")
                            .char_limit(4096),
                    )
                    .changed()
                {
                    self.dirty = true;
                }
                if ui
                    .add_enabled(!self.reading_or_writing(), egui::Button::new("导入结构"))
                    .clicked()
                {
                    action = Some(StructureAction::Import);
                }
                if ui
                    .add_enabled(
                        !self.reading_or_writing() && !self.fields.is_empty(),
                        egui::Button::new("导出 CSX"),
                    )
                    .clicked()
                {
                    action = Some(StructureAction::Export);
                }
                if self.reading_or_writing() {
                    ui.spinner();
                }
                if self.dirty {
                    ui.label(egui::RichText::new("未保存").color(theme::AMBER));
                }
                if let Some(source) = &self.source {
                    let label = source
                        .file_name()
                        .unwrap_or(source.as_os_str())
                        .to_string_lossy();
                    ui.add_sized(
                        [150.0, 24.0],
                        egui::Label::new(theme::muted(label)).truncate(),
                    )
                    .on_hover_text(source.display().to_string());
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
            if !self.warnings.is_empty() {
                if theme::quiet(ui, &format!("导入提示（{}）", self.warnings.len())).clicked()
                {
                    self.warnings_open = !self.warnings_open;
                }
                if self.warnings_open {
                    egui::ScrollArea::vertical()
                        .id_salt("structure_warnings")
                        .max_height(135.0)
                        .show_rows(ui, 24.0, self.warnings.len(), |ui, rows| {
                            for index in rows {
                                let warning = &self.warnings[index];
                                let preview = theme::preview(warning, 200);
                                ui.add_sized(
                                    [ui.available_width(), 24.0],
                                    egui::Label::new(
                                        egui::RichText::new(preview.as_ref()).color(theme::AMBER),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(preview.as_ref());
                            }
                        });
                }
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("基地址");
                ui.add(hex_field(&mut self.base, "十六进制地址", 144.0));
                if ui
                    .add_enabled(
                        self.fields.len() < MAX_STRUCTURE_FIELDS,
                        egui::Button::new("新增字段"),
                    )
                    .clicked()
                {
                    self.draft = Some(StructureDraft {
                        offset: "+0".into(),
                        ..StructureDraft::default()
                    });
                }
                ui.label(theme::muted(format!("{} 个字段", self.fields.len())));
            });
            let base = parse_address(&self.base);
            if image.is_none() {
                ui.label(theme::muted("打开快照后即可按基地址读取字段。"));
            } else if let Err(error) = &base {
                feedback(ui, &format!("基地址无效：{error}"));
            }
            if self.fields.is_empty() {
                ui.add_space(8.0);
                ui.label(theme::muted(
                    "指定字段的偏移和数据类型，并在同一快照中比较它们的值。",
                ));
                return;
            }
            ui.separator();
            let remaining = (ui.available_width() - 400.0).max(160.0);
            let columns = [remaining * 0.4, 88.0, 120.0, 142.0, remaining * 0.6];
            labels(ui, &columns, ["名称", "偏移", "类型", "地址", "数值"]);
            egui::ScrollArea::vertical()
                .id_salt("analysis_structures")
                .max_height(390.0)
                .auto_shrink([false, true])
                .show_rows(ui, ROW_HEIGHT, self.fields.len(), |ui, range| {
                    for index in range {
                        let field = &self.fields[index];
                        let row = image.zip(base.as_ref().ok()).and_then(|(image, &base)| {
                            read_structure(image, base, std::slice::from_ref(field)).pop()
                        });
                        striped(ui, index, |ui| {
                            let display_name = if field.name.is_empty() {
                                "未命名字段"
                            } else {
                                &field.name
                            };
                            let preview = theme::preview(display_name, 96);
                            let name = ui
                                .add_sized(
                                    [columns[0], ROW_HEIGHT],
                                    egui::Button::selectable(
                                        self.selected == Some(index),
                                        preview.as_ref(),
                                    ),
                                )
                                .on_hover_text(preview.as_ref());
                            name.context_menu(|ui| {
                                if ui.button("复制字段名称").clicked() {
                                    ui.ctx().copy_text(field.name.clone());
                                    ui.close();
                                }
                            });
                            if name.clicked() {
                                self.selected = Some(index);
                            }
                            if name.double_clicked() {
                                edit = Some(index);
                            }
                            cell(ui, columns[1], theme::mono(signed_hex(field.offset)));
                            cell(
                                ui,
                                columns[2],
                                theme::muted(kind_label(field.value_type.kind())),
                            );
                            let address = row.as_ref().and_then(|row| row.address);
                            let target = address.filter(|&address| {
                                image.is_some_and(|image| image.offset(address).is_ok())
                            });
                            let address_text = address
                                .map_or_else(|| "—".into(), |address| format!("{address:016X}"));
                            if target.is_some() {
                                if ui
                                    .add_sized(
                                        [columns[3], ROW_HEIGHT],
                                        egui::Button::new(theme::mono(address_text)).frame(false),
                                    )
                                    .on_hover_text("转到内存")
                                    .clicked()
                                {
                                    jump = target;
                                }
                            } else {
                                cell(ui, columns[3], theme::muted(address_text));
                            }
                            if let Some(error) = row.as_ref().and_then(|row| row.error.as_ref()) {
                                cell(
                                    ui,
                                    columns[4],
                                    egui::RichText::new("无法读取").color(theme::ERROR),
                                )
                                .on_hover_text(error);
                            } else {
                                let text = row
                                    .as_ref()
                                    .and_then(|row| row.value.as_deref())
                                    .unwrap_or("—");
                                let preview = theme::preview(text, 120);
                                ui.add_sized(
                                    [columns[4], ROW_HEIGHT],
                                    egui::Label::new(theme::mono(preview.as_ref()))
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(preview.as_ref())
                                .context_menu(|ui| {
                                    if ui.button("复制完整值").clicked() {
                                        ui.ctx().copy_text(text.into());
                                        ui.close();
                                    }
                                });
                            }
                        });
                    }
                });
            if let Some(index) = self.selected {
                ui.separator();
                ui.horizontal(|ui| {
                    if theme::quiet(ui, "编辑所选字段").clicked() {
                        edit = Some(index);
                    }
                    if theme::quiet(ui, "移除所选字段").clicked() {
                        remove = Some(index);
                    }
                });
            }
        });
        if let Some(index) = remove {
            self.fields.remove(index);
            self.selected = None;
            self.dirty = true;
        }
        if let Some(index) = edit {
            let field = &self.fields[index];
            self.draft = Some(StructureDraft {
                index: Some(index),
                name: field.name.clone(),
                offset: signed_hex(field.offset),
                ty: field.value_type.into(),
                show_hex: field.show_hex,
                error: None,
            });
        }
        if ui.is_enabled()
            && let Some(draft) = &mut self.draft
        {
            let mut open = true;
            if let Some(field) = draft.window(ui.ctx(), &mut open) {
                if let Some(index) = draft.index {
                    self.fields[index] = field;
                } else {
                    self.fields.push(field);
                }
                self.selected = draft.index.or_else(|| self.fields.len().checked_sub(1));
                self.dirty = true;
                open = false;
            }
            if !open {
                self.draft = None;
            }
        }
        self.draw_import_dialog(ui.ctx());
        action.or_else(|| jump.map(StructureAction::Jump))
    }

    fn draw_import_dialog(&mut self, ctx: &egui::Context) {
        let dirty = self.is_dirty();
        let Some(pending) = &mut self.pending else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("structure_import")).show(ctx, |ui| {
            theme::section(ui, "选择要载入的结构");
            ui.set_min_width(392.0);
            ui.label(theme::muted(
                pending
                    .path
                    .file_name()
                    .unwrap_or(pending.path.as_os_str())
                    .to_string_lossy(),
            ));
            if dirty {
                ui.label(
                    egui::RichText::new("载入会替换当前结构中的未保存更改。").color(theme::AMBER),
                );
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("import_structure_layouts")
                .max_height(200.0)
                .show(ui, |ui| {
                    for (index, layout) in pending.import.layouts.iter().enumerate() {
                        let label = format!(
                            "{} · {} 个字段",
                            theme::preview(&layout.name, 55),
                            layout.fields.len()
                        );
                        let button =
                            egui::Button::selectable(pending.selected == Some(index), label);
                        if ui.add_sized([ui.available_width(), 29.0], button).clicked() {
                            pending.selected = Some(index);
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if theme::quiet(ui, "取消").clicked() {
                    cancel = true;
                }
                ui.add_enabled_ui(pending.selected.is_some(), |ui| {
                    accept = theme::primary(
                        ui,
                        if dirty {
                            "替换并载入"
                        } else {
                            "载入所选结构"
                        },
                    )
                    .clicked();
                });
            });
        });
        if accept {
            if let Some(mut pending) = self.pending.take()
                && let Some(index) = pending.selected
            {
                let layout = pending.import.layouts.swap_remove(index);
                self.replace(pending.path, layout, pending.import.warnings);
            }
        } else if cancel || response.should_close() {
            self.pending = None;
        }
    }
}

impl StructureDraft {
    fn window(&mut self, ctx: &egui::Context, open: &mut bool) -> Option<StructureField> {
        let mut result = None;
        let mut cancel = false;
        egui::Window::new(if self.index.is_some() {
            "编辑结构字段"
        } else {
            "新增结构字段"
        })
        .id(egui::Id::new("structure_field"))
        .open(open)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(338.0);
            egui::Grid::new("structure_field_fields")
                .spacing([10.0, 10.0])
                .show(ui, |ui| {
                    ui.label("名称");
                    ui.add_sized(
                        [230.0, 26.0],
                        egui::TextEdit::singleline(&mut self.name)
                            .desired_width(230.0)
                            .hint_text("例如 生命值")
                            .char_limit(4096),
                    );
                    ui.end_row();
                    ui.label("有符号偏移");
                    ui.add_sized(
                        [230.0, 25.0],
                        hex_field(&mut self.offset, "例如 +10 或 -08", 230.0),
                    );
                    ui.end_row();
                    ui.label("数据类型");
                    ui.horizontal(|ui| self.ty.ui(ui, "structure_type", false));
                    ui.end_row();
                    if self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits {
                        ui.label("显示格式");
                        let label = if self.ty.kind.is_float() {
                            "十六进制位模式"
                        } else {
                            "十六进制"
                        };
                        ui.checkbox(&mut self.show_hex, label);
                        ui.end_row();
                    }
                });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
            ui.horizontal(|ui| {
                if theme::quiet(ui, "取消").clicked() {
                    cancel = true;
                }
                if theme::primary(ui, "保存字段").clicked() {
                    match self.field() {
                        Ok(field) => result = Some(field),
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            });
        });
        if cancel {
            *open = false;
        }
        result
    }

    fn field(&self) -> ce_core::Result<StructureField> {
        let offset = parse_address_offset(&self.offset)?;
        let value_type = self.ty.value_type()?;
        if value_type.width() > MAX_STRUCTURE_FIELD_BYTES {
            return Err(Error::Invalid(format!(
                "结构字段最多包含 {MAX_STRUCTURE_FIELD_BYTES} 字节"
            )));
        }
        if self.name.trim().is_empty() && self.index.is_none() {
            return Err(Error::Invalid("请输入字段名称".into()));
        }
        let show_hex = self.show_hex && (self.ty.kind.is_numeric() || self.ty.kind == Kind::Bits);
        Ok(StructureField {
            name: self.name.clone(),
            offset,
            value_type,
            show_hex,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::StructureDraft;
    use ce_core::{Kind, Snapshot, read_structure};

    #[test]
    fn structure_draft_reads_a_signed_offset_without_wrapping() {
        let mut draft = StructureDraft {
            name: "Field".into(),
            offset: "-02".into(),
            ..StructureDraft::default()
        };
        draft.ty.kind = Kind::U16;
        let field = draft.field().unwrap();
        let image = Snapshot::new(0x1000, vec![0x34, 0x12, 0, 0]).unwrap();
        let rows = read_structure(&image, 0x1002, std::slice::from_ref(&field));
        assert_eq!(rows[0].value.as_deref(), Some("4660"));
        assert!(read_structure(&image, 1, &[field])[0].error.is_some());
    }
}
