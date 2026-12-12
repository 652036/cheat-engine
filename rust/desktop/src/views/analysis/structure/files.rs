use super::{LayoutOrigin, PendingImport, StructureEvent, StructureView};
use crate::theme;
use ce_core::{Error, StructureImport, StructureLayout};
use eframe::egui;
use std::path::PathBuf;

impl StructureView {
    pub(in crate::views::analysis) fn start_import(&mut self, path: PathBuf) {
        self.start(move || {
            StructureLayout::load(&path).map(|import| StructureEvent::Loaded(path, import))
        });
    }

    pub(in crate::views::analysis) fn start_save(&mut self, path: PathBuf, overwrite: bool) {
        let layout = self.layout_set();
        if self.source_name_conflict() {
            self.error = Some("结构名称与同一文件内的其他布局重复，请更名后保存。".into());
            return;
        }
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

    pub(super) fn layout(&self) -> StructureLayout {
        let name = if self.name.trim().is_empty() && self.original_name.as_ref() != Some(&self.name)
        {
            "未命名结构"
        } else {
            self.name.as_str()
        };
        StructureLayout {
            name: name.into(),
            fields: self.fields.clone(),
        }
    }

    pub(super) fn source_name_conflict(&self) -> bool {
        self.original_name.as_ref() != Some(&self.name)
            && !self.companions.is_empty()
            && (self.name.trim().is_empty()
                || self
                    .companions
                    .iter()
                    .any(|layout| layout.name.to_lowercase() == self.name.to_lowercase()))
    }

    pub(super) fn layout_set(&self) -> StructureImport {
        let mut layouts = self.companions.clone();
        layouts.insert(self.source_index, self.layout());
        StructureImport {
            layouts,
            warnings: Vec::new(),
            protected_source: self.protected_source.clone(),
        }
    }

    fn start(&mut self, run: impl FnOnce() -> ce_core::Result<StructureEvent> + Send + 'static) {
        self.error = self
            .job
            .start("ce-structure-file", run)
            .err()
            .map(|error| error.to_string());
    }

    pub(in crate::views::analysis) fn poll(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<StructureEvent> {
        self.job
            .poll(ctx)
            .map(|result| result.unwrap_or_else(StructureEvent::Failed))
    }

    pub(in crate::views::analysis) fn imported(&mut self, path: PathBuf, import: StructureImport) {
        self.offer(LayoutOrigin::File(path), import);
    }

    pub(super) fn offer(&mut self, origin: LayoutOrigin, import: StructureImport) {
        if import.layouts.len() == 1
            && !self.is_dirty()
            && (!matches!(origin, LayoutOrigin::Guess) || self.fields.is_empty())
        {
            self.replace(origin, import, 0);
        } else if import.layouts.is_empty() {
            self.error = Some("文件中没有可导入的结构。".into());
            self.warnings = import.warnings;
            self.warnings_open = !self.warnings.is_empty();
        } else {
            let selected = (import.layouts.len() == 1).then_some(0);
            self.pending = Some(PendingImport {
                origin,
                import,
                selected,
            });
        }
    }

    pub(in crate::views::analysis) fn saved(&mut self, path: PathBuf, layout: &StructureImport) {
        if self.layout_set() == *layout {
            self.dirty = false;
            self.source = Some(path);
        }
    }

    pub(in crate::views::analysis) fn failed(&mut self, error: &Error) {
        self.error = Some(format!("结构文件操作失败：{error}"));
    }

    pub(super) fn choose_table(&mut self, layouts: &[StructureLayout], index: usize) {
        let import = StructureImport {
            layouts: layouts.to_vec(),
            ..StructureImport::default()
        };
        if self.is_dirty() {
            self.pending = Some(PendingImport {
                origin: LayoutOrigin::Table,
                import,
                selected: Some(index),
            });
        } else {
            self.replace(LayoutOrigin::Table, import, index);
        }
    }

    fn replace(&mut self, origin: LayoutOrigin, mut import: StructureImport, index: usize) {
        self.expanded.clear();
        self.name_locked = has_incoming_reference(&import.layouts, index);
        let layout = import.layouts.remove(index);
        self.source_index = index;
        self.companions = import.layouts;
        self.original_name = Some(layout.name.clone());
        self.name = layout.name;
        self.fields = layout.fields;
        self.selected = None;
        self.draft = None;
        self.dirty = matches!(origin, LayoutOrigin::Guess);
        self.source = match origin {
            LayoutOrigin::File(path) => Some(path),
            _ => None,
        };
        self.undo.clear();
        self.redo.clear();
        self.error = None;
        self.field_filter.clear();
        self.differences_only = false;
        self.warnings = import.warnings;
        self.protected_source = import.protected_source;
        self.warnings_open = self.protected_source.is_some();
    }

    pub(super) fn draw_import_dialog(&mut self, ctx: &egui::Context) {
        let dirty = self.is_dirty();
        let Some(pending) = &mut self.pending else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("structure_import")).show(ctx, |ui| {
            theme::section(ui, "选择要载入的结构");
            ui.set_min_width(392.0);
            let source = match &pending.origin {
                LayoutOrigin::File(path) => path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy(),
                LayoutOrigin::Table => "当前地址表".into(),
                LayoutOrigin::Guess => "根据当前样本推测的字段布局，请核对类型和边界。".into(),
            };
            ui.label(theme::muted(theme::preview(&source, 55).as_ref()));
            if pending.import.layouts.len() > 1 {
                ui.label(theme::muted(
                    "所选结构可编辑，导出时保留同一文件中的全部布局。",
                ));
            }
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
            if let Some(pending) = self.pending.take()
                && let Some(index) = pending.selected
            {
                self.replace(pending.origin, pending.import, index);
            }
        } else if cancel || response.should_close() {
            self.pending = None;
        }
    }
}

// Renaming a referenced root would silently leave incoming edges dangling.
fn has_incoming_reference(layouts: &[StructureLayout], index: usize) -> bool {
    let name = layouts[index].name.to_lowercase();
    let mut stack = layouts.iter().collect::<Vec<_>>();
    while let Some(layout) = stack.pop() {
        for reference in layout
            .fields
            .iter()
            .filter_map(|field| field.reference.as_ref())
        {
            match &reference.target {
                ce_core::StructureTarget::Named(target) if target.to_lowercase() == name => {
                    return true;
                }
                ce_core::StructureTarget::Local(local) => stack.push(local),
                _ => (),
            }
        }
    }
    false
}
