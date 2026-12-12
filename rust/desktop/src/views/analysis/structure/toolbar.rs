use super::super::feedback;
use super::{StructureAction, StructureView};
use crate::theme;
use ce_core::StructureLayout;
use eframe::egui;

impl StructureView {
    pub(super) fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        layouts: &[StructureLayout],
    ) -> Option<StructureAction> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, "结构");
            if ui
                .add_enabled(
                    !self.name_locked,
                    egui::TextEdit::singleline(&mut self.name)
                        .desired_width(165.0)
                        .hint_text("结构名称")
                        .char_limit(4096),
                )
                .on_disabled_hover_text("名称已被同一文件中的字段引用，保留原名以维护引用关系。")
                .changed()
            {
                self.dirty = true;
            }
            if !self.companions.is_empty() {
                ui.label(theme::muted(format!(
                    "第 {} / {} 个",
                    self.source_index + 1,
                    self.companions.len() + 1
                )));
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
                    egui::Button::new(if self.companions.is_empty() {
                        "导出 CSX"
                    } else {
                        "导出全部 CSX"
                    }),
                )
                .clicked()
            {
                action = Some(StructureAction::Export);
            }
            ui.add_enabled_ui(!self.reading_or_writing(), |ui| {
                ui.menu_button("地址表结构", |ui| {
                    if ui
                        .add_enabled(
                            !self.fields.is_empty(),
                            egui::Button::new(if self.companions.is_empty() {
                                "追加当前结构到地址表"
                            } else {
                                "追加整组结构到地址表"
                            }),
                        )
                        .clicked()
                    {
                        if self.source_name_conflict() {
                            self.error =
                                Some("结构名称与同一文件内的其他布局重复，请更名后追加。".into());
                        } else {
                            action = Some(StructureAction::Store(self.layout_set().layouts));
                        }
                        ui.close();
                    }
                    ui.separator();
                    ui.label(theme::muted("从当前地址表载入"));
                    if layouts.is_empty() {
                        ui.label(theme::muted("暂无结构"));
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                for (index, layout) in layouts.iter().enumerate() {
                                    if ui
                                        .button(theme::preview(&layout.name, 42).as_ref())
                                        .clicked()
                                    {
                                        self.choose_table(layouts, index);
                                        ui.close();
                                    }
                                }
                            });
                    }
                });
            });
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
            if theme::quiet(ui, &format!("导入提示（{}）", self.warnings.len())).clicked() {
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
        action
    }
}
