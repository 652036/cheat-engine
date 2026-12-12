//! Child layouts are read-only views. Opening a child never replaces the root's
//! draft, schema, address text, undo stack, or complete source layout set.

use super::{StructureAction, StructureLayout, StructureView, feedback, samples};
use crate::theme;
use ce_core::{Snapshot, resolve_structure};
use eframe::egui;

pub(super) struct Level {
    field: usize,
    layout: StructureLayout,
    bases: Vec<u64>,
    previous_filter: String,
    previous_selection: Option<usize>,
}

impl StructureView {
    pub(super) fn viewed_fields(&self) -> &[ce_core::StructureField] {
        self.expanded
            .last()
            .map_or(&self.fields, |child| &child.layout.fields)
    }

    pub(super) fn expand(&mut self, image: &Snapshot, field: usize) {
        match self.resolve(image, field) {
            Ok((layout, bases)) => {
                self.expanded.push(Level {
                    field,
                    layout,
                    bases,
                    previous_filter: std::mem::take(&mut self.field_filter),
                    previous_selection: self.selected.take(),
                });
                self.error = None;
            }
            Err(error) => self.error = Some(format!("无法展开结构（{error}）")),
        }
    }

    fn resolve(
        &self,
        image: &Snapshot,
        field: usize,
    ) -> ce_core::Result<(StructureLayout, Vec<u64>)> {
        let bases = samples::parse_bases(&self.base, &self.other_bases)?;
        let set = self.layout_set();
        let path: Vec<_> = self
            .expanded
            .iter()
            .map(|level| level.field)
            .chain(std::iter::once(field))
            .collect();
        let result = resolve_structure(&set.layouts, self.source_index, image, &bases, &path)?;
        Ok((result.layout.clone(), result.bases))
    }

    fn back(&mut self) {
        if let Some(previous) = self.expanded.pop() {
            self.selected = previous.previous_selection;
            self.field_filter = previous.previous_filter;
            self.error = None;
        }
    }

    pub(super) fn exit_children(&mut self) {
        while !self.expanded.is_empty() {
            self.back();
        }
    }

    pub(super) fn view_child(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
    ) -> Option<StructureAction> {
        let child = self.expanded.last()?;
        let mut back = false;
        let mut root = false;
        ui.horizontal_wrapped(|ui| {
            back = ui.button("返回上一级").clicked();
            if self.expanded.len() > 1 {
                root = ui.button("返回主结构").clicked();
            }
            theme::section(ui, &format!("第 {} 层", self.expanded.len()));
            let name = if child.layout.name.is_empty() {
                "未命名局部结构"
            } else {
                &child.layout.name
            };
            ui.label(theme::preview(name, 45).as_ref())
                .on_hover_text(name);
            ui.label(theme::muted("只读 · 返回主结构可编辑和导出"));
        });
        if root || back {
            if root {
                self.exit_children()
            } else {
                self.back()
            }
            return None;
        }
        let bases = child.bases.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label("展开时基址");
            for base in &bases {
                ui.label(theme::mono(format!("{base:016X}")));
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.field_filter)
                    .desired_width(145.0)
                    .hint_text("筛选字段名称")
                    .char_limit(256),
            );
            if bases.len() > 1 {
                ui.checkbox(&mut self.differences_only, "只看差异");
            }
        });
        if let Some(error) = &self.error {
            feedback(ui, error);
        }
        ui.separator();
        self.sample_table(ui, image, &bases)
    }
}
