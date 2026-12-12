mod analysis;
pub(crate) mod custom;
mod memory;
mod pointers;
#[cfg(test)]
mod tests;
mod watch;

use ce_core::{Kind, LegacyEncoding, Snapshot, ValueType};
use eframe::egui;

use crate::{Studio, theme};

#[derive(Default)]
pub(crate) struct Views {
    memory: memory::MemoryView,
    table: watch::WatchView,
    pointers: pointers::PointerView,
    analysis: analysis::AnalysisView,
}

/// Ordinary opens start a new address space, even when the file has the
/// same size. A continuation requires the explicit “next snapshot” action or
/// detaching a live publisher while keeping its last verified image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetChange {
    Replace,
    SameLayout,
    AttachPointerResults,
}

impl Studio {
    pub(crate) fn classify_change(
        &self,
        image: &Snapshot,
        from_file: bool,
        preserve_scan: bool,
    ) -> TargetChange {
        if preserve_scan && self.snapshot().is_some_and(|old| old.same_layout(image)) {
            TargetChange::SameLayout
        } else if from_file
            && self.snapshot().is_none()
            && self.views.pointers.accepts_first_source(image)
        {
            TargetChange::AttachPointerResults
        } else {
            TargetChange::Replace
        }
    }

    pub(crate) fn target_changed(&mut self, change: TargetChange) {
        self.jump_address = None;
        self.extensions_target_changed();
        self.debugger_target_changed();
        self.views.analysis.target_changed();
        if change == TargetChange::SameLayout {
            self.views.memory.same_layout_changed();
            self.views.table.same_layout_changed();
        } else {
            self.views.memory = memory::MemoryView::default();
            self.views.table.target_changed();
        }
        if change == TargetChange::Replace {
            self.views.pointers.target_changed();
        } else {
            self.views.pointers.same_layout_changed();
        }
    }

    pub(crate) fn table_changed(&mut self) {
        self.views.table.table_changed();
    }
}

fn signed_hex(value: i64) -> String {
    let sign = if value < 0 { '-' } else { '+' };
    format!("{sign}{:X}", value.unsigned_abs())
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::U8 => "U8 · 无符号",
        Kind::U16 => "U16 · 无符号",
        Kind::U32 => "U32 · 无符号",
        Kind::U64 => "U64 · 无符号",
        Kind::I8 => "I8 · 有符号",
        Kind::I16 => "I16 · 有符号",
        Kind::I32 => "I32 · 有符号",
        Kind::I64 => "I64 · 有符号",
        Kind::F32 => "F32 · 单精度",
        Kind::F64 => "F64 · 双精度",
        Kind::Utf8 => "UTF-8 文本",
        Kind::Utf16 => "UTF-16LE 文本",
        Kind::Bytes => "字节数组",
        Kind::Bits => "位字段",
        Kind::CodePage(encoding) => encoding.label(),
        Kind::Custom(_) => "自定义数值",
        Kind::UnboundCustom => "自定义 · 待绑定",
        Kind::Group => "分组",
    }
}

const VALUE_KINDS: [Kind; 14] = [
    Kind::U8,
    Kind::U16,
    Kind::U32,
    Kind::U64,
    Kind::I8,
    Kind::I16,
    Kind::I32,
    Kind::I64,
    Kind::F32,
    Kind::F64,
    Kind::Utf8,
    Kind::Utf16,
    Kind::Bytes,
    Kind::Bits,
];

#[derive(Clone)]
struct TypeInput {
    kind: Kind,
    len: usize,
    bit_start: u8,
}

impl Default for TypeInput {
    fn default() -> Self {
        Self {
            kind: Kind::U32,
            len: 4,
            bit_start: 0,
        }
    }
}

impl From<ValueType> for TypeInput {
    fn from(ty: ValueType) -> Self {
        Self {
            kind: ty.kind(),
            len: ty.len(),
            bit_start: ty.bit_start(),
        }
    }
}

impl TypeInput {
    fn value_type(&self) -> ce_core::Result<ValueType> {
        match self.kind {
            Kind::Bits => ValueType::bits(self.bit_start, self.len),
            kind => ValueType::new(kind, self.len),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, id: &'static str, groups: bool) {
        egui::ComboBox::from_id_salt(id)
            .width(122.0)
            .selected_text(kind_label(self.kind))
            .show_ui(ui, |ui| {
                if let Some(kind) = custom::options(ui, self.kind) {
                    self.kind = kind;
                }
                for kind in VALUE_KINDS
                    .into_iter()
                    .chain(LegacyEncoding::ALL.map(Kind::CodePage))
                    .chain(groups.then_some(Kind::Group))
                {
                    if ui
                        .selectable_value(&mut self.kind, kind, kind_label(kind))
                        .changed()
                    {
                        self.len = self
                            .len
                            .clamp(1, if kind == Kind::Bits { 64 } else { usize::MAX });
                    }
                }
            });
        match self.kind {
            Kind::Custom(_) => {
                custom::editor(ui, &mut self.kind);
            }
            Kind::Bits => {
                ui.label("起始位");
                ui.add(egui::DragValue::new(&mut self.bit_start).range(0..=7));
                ui.label("位数");
                ui.add(egui::DragValue::new(&mut self.len).range(1..=64));
            }
            Kind::Utf8 | Kind::Utf16 | Kind::CodePage(_) | Kind::Bytes => {
                ui.label(if self.kind == Kind::Utf16 {
                    "代码单元"
                } else {
                    "字节数"
                });
                ui.add(egui::DragValue::new(&mut self.len).range(1..=1_048_576));
            }
            _ => {}
        }
    }
}

fn hex_field<'a>(value: &'a mut String, hint: &'static str, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .font(egui::TextStyle::Monospace)
        .desired_width(width)
        .hint_text(hint)
        .char_limit(128)
}

fn feedback(ui: &mut egui::Ui, message: &str) {
    ui.label(egui::RichText::new(message).color(theme::ERROR));
}

fn empty(ui: &mut egui::Ui, heading: &str, description: &str) {
    theme::card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add_space(22.0);
        ui.vertical_centered(|ui| {
            theme::section(ui, heading);
            ui.label(theme::muted(description));
        });
        ui.add_space(22.0);
    });
}
