//! CSX layout sets, comparison samples and a bounded schema edit history.

mod draft;
mod files;
mod navigation;
mod samples;
mod toolbar;

use super::super::{TypeInput, feedback, hex_field, signed_hex};
use super::jobs::Job;
use crate::theme;
use ce_core::{
    Error, MAX_GUESS_BYTES, MAX_STRUCTURE_FIELDS, Snapshot, StructureField, StructureImport,
    StructureLayout, ValueType,
};
use eframe::egui;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

const MAX_UNDO: usize = 16;

impl crate::Studio {
    /// The active CSX and the original, potentially lossy import may differ
    /// after Save As. Only the former is eligible for a same-format overwrite.
    pub(crate) fn structure_source_paths(&self) -> (Option<&Path>, Option<&Path>) {
        let view = &self.views.analysis.structure;
        (view.source.as_deref(), view.protected_source.as_deref())
    }
}

#[derive(Default)]
pub(super) struct StructureView {
    base: String,
    initialized: bool,
    other_bases: String,
    guess_len: usize,
    differences_only: bool,
    field_filter: String,
    fields: Vec<StructureField>,
    companions: Vec<StructureLayout>,
    source_index: usize,
    name_locked: bool,
    expanded: Vec<navigation::Level>,
    undo: VecDeque<Vec<StructureField>>,
    redo: Vec<Vec<StructureField>>,
    selected: Option<usize>,
    draft: Option<StructureDraft>,
    name: String,
    source: Option<PathBuf>,
    protected_source: Option<PathBuf>,
    original_name: Option<String>,
    dirty: bool,
    warnings: Vec<String>,
    warnings_open: bool,
    pending: Option<PendingImport>,
    job: Job<StructureEvent>,
    error: Option<String>,
}

enum LayoutOrigin {
    File(PathBuf),
    Table,
    Guess,
}

struct PendingImport {
    origin: LayoutOrigin,
    import: StructureImport,
    selected: Option<usize>,
}

pub(super) enum StructureAction {
    Jump(u64),
    Import,
    Export,
    Watch(u64, ValueType, String),
    Store(Vec<StructureLayout>),
}

pub(super) enum StructureEvent {
    Loaded(PathBuf, StructureImport),
    Saved(PathBuf, StructureImport),
    Overwrite(PathBuf),
    Failed(Error),
}

#[derive(Default)]
struct StructureDraft {
    custom_name: Option<String>,
    reference: Option<ce_core::StructureReference>,
    index: Option<usize>,
    name: String,
    offset: String,
    ty: TypeInput,
    show_hex: bool,
    error: Option<String>,
}

impl StructureView {
    pub(super) fn set_base(&mut self, address: u64) {
        self.exit_children();
        self.base = format!("{address:X}");
        self.initialized = true;
        self.selected = None;
        self.guess_len = 0;
        self.error = None;
    }

    pub(super) fn target_changed(&mut self) {
        self.exit_children();
        self.base.clear();
        self.other_bases.clear();
        self.guess_len = 0;
        self.initialized = false;
        self.selected = None;
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| matches!(pending.origin, LayoutOrigin::Guess))
        {
            self.pending = None;
        }
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty || self.draft.is_some()
    }

    pub(super) fn stored(&mut self) {
        self.dirty = false;
        self.source = None;
        self.error = None;
    }

    pub(super) fn reading_or_writing(&self) -> bool {
        self.job.running()
    }

    pub(super) fn import_dialog_open(&self) -> bool {
        self.pending.is_some() || self.draft.is_some()
    }

    fn before_field_change(&mut self) {
        if self.undo.len() == MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(self.fields.clone());
        self.redo.clear();
        self.dirty = true;
        self.error = None;
    }

    fn history(&mut self, undo: bool) {
        if undo {
            if let Some(previous) = self.undo.pop_back() {
                self.redo
                    .push(std::mem::replace(&mut self.fields, previous));
            }
        } else if let Some(next) = self.redo.pop() {
            self.undo
                .push_back(std::mem::replace(&mut self.fields, next));
        }
        self.selected = None;
        self.dirty = true;
    }

    pub(super) fn view(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
        layouts: &[StructureLayout],
    ) -> Option<StructureAction> {
        if !self.initialized
            && let Some(image) = image
        {
            self.set_base(image.base());
        }
        let mut action = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !self.expanded.is_empty() {
                action = self.view_child(ui, image);
                return;
            }
            action = self.toolbar(ui, layouts);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("基地址");
                ui.add(hex_field(&mut self.base, "十六进制地址", 145.0));
                ui.label("比较地址");
                ui.add(
                    egui::TextEdit::singleline(&mut self.other_bases)
                        .desired_width(230.0)
                        .hint_text("逗号分隔，最多另加 7 个")
                        .char_limit(256),
                );
                if ui.button("清除比较").clicked() {
                    self.other_bases.clear();
                    self.differences_only = false;
                }
                ui.add_enabled_ui(!self.other_bases.trim().is_empty(), |ui| {
                    ui.checkbox(&mut self.differences_only, "只看差异");
                });
            });
            let bases = samples::parse_bases(&self.base, &self.other_bases);
            if image.is_none() {
                ui.label(theme::muted("打开快照后即可按基地址读取字段。"));
            } else if let Err(error) = &bases {
                feedback(ui, &format!("结构地址无效：{error}"));
            }
            if self.guess_len == 0 {
                self.guess_len = bases
                    .as_ref()
                    .ok()
                    .and_then(|bases| {
                        let image = image?;
                        bases
                            .iter()
                            .filter_map(|&base| {
                                image.offset(base).ok().map(|offset| image.len() - offset)
                            })
                            .min()
                    })
                    .unwrap_or(64)
                    .min(64);
            }
            let bases = bases.as_deref().unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                let room = self.fields.len() < MAX_STRUCTURE_FIELDS;
                if ui
                    .add_enabled(room, egui::Button::new("新增字段"))
                    .clicked()
                {
                    let offset = self
                        .fields
                        .iter()
                        .map(|field| field.offset.saturating_add(field.value_type.width() as i64))
                        .max()
                        .unwrap_or(0);
                    self.draft = Some(StructureDraft {
                        offset: signed_hex(offset),
                        ..Default::default()
                    });
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.field_filter)
                        .desired_width(128.0)
                        .hint_text("筛选字段名称")
                        .char_limit(256),
                );
                ui.label(theme::muted(format!("{} 个字段", self.fields.len())));
                ui.separator();
                ui.label("识别字节数");
                ui.add(egui::DragValue::new(&mut self.guess_len).range(1..=MAX_GUESS_BYTES));
                if ui
                    .add_enabled(
                        image.is_some() && !bases.is_empty() && !self.reading_or_writing(),
                        egui::Button::new("自动识别"),
                    )
                    .on_hover_text("根据样本推测对齐数值、文本和字节数组，识别结果须手动核对。")
                    .clicked()
                    && let Some(image) = image
                {
                    match StructureLayout::suggest(image, bases, self.guess_len) {
                        Ok(layout) => self.offer(
                            LayoutOrigin::Guess,
                            StructureImport {
                                layouts: vec![layout],
                                warnings: vec![
                                    "类型根据各样本的字节推测，请核对字段名称、偏移和数据类型。"
                                        .into(),
                                ],
                                ..StructureImport::default()
                            },
                        ),
                        Err(error) => self.error = Some(format!("无法识别：{error}")),
                    }
                }
                if ui
                    .add_enabled(!self.undo.is_empty(), egui::Button::new("撤销字段"))
                    .clicked()
                {
                    self.history(true);
                }
                if ui
                    .add_enabled(!self.redo.is_empty(), egui::Button::new("重做字段"))
                    .clicked()
                {
                    self.history(false);
                }
            });
            if self.fields.is_empty() {
                ui.label(theme::muted(
                    "可从当前快照推测布局，或手动添加字段、导入 CSX 和 CT 文件。",
                ));
                return;
            }
            ui.separator();
            action = self.sample_table(ui, image, bases).or(action.take());
            if self.expanded.is_empty() {
                self.field_actions(ui);
            }
        });
        if ui.is_enabled() && self.pending.is_none() {
            self.draft_dialog(ui.ctx());
        }
        self.draw_import_dialog(ui.ctx());
        action
    }

    fn field_actions(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.fields.is_sorted_by_key(|field| field.offset),
                    egui::Button::new("按偏移排序"),
                )
                .clicked()
            {
                self.before_field_change();
                self.fields.sort_by_key(|field| field.offset);
                self.selected = None;
            }
            let Some(index) = self.selected else {
                ui.label(theme::muted(
                    "双击字段名编辑，单击数值转到内存，右键数值加入地址表。",
                ));
                return;
            };
            if ui.button("编辑所选字段").clicked() {
                self.edit(index, false);
            }
            if ui
                .add_enabled(
                    self.fields.len() < MAX_STRUCTURE_FIELDS,
                    egui::Button::new("复制字段"),
                )
                .clicked()
            {
                self.edit(index, true);
            }
            for (label, next) in [
                ("上移", index.checked_sub(1)),
                ("下移", (index + 1 < self.fields.len()).then_some(index + 1)),
            ] {
                if ui
                    .add_enabled(next.is_some(), egui::Button::new(label))
                    .clicked()
                    && let Some(next) = next
                {
                    self.before_field_change();
                    self.fields.swap(index, next);
                    self.selected = Some(next);
                }
            }
            if ui.button("移除所选字段").clicked() {
                self.before_field_change();
                self.fields.remove(index);
                self.selected = None;
            }
        });
    }
}
