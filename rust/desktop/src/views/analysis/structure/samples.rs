use super::super::super::{kind_label, signed_hex};
use super::super::{ROW_HEIGHT, cell, striped};
use super::{StructureAction, StructureView};
use crate::theme;
use ce_core::{
    Error, FieldMatch, MAX_STRUCTURE_SAMPLES, Result, Snapshot, StructureField, StructureRow,
    compare_field, field_match, parse_address,
};
use eframe::egui;

pub(super) fn parse_bases(base: &str, others: &str) -> Result<Vec<u64>> {
    let mut bases = vec![parse_address(base)?];
    for item in others
        .split(|ch: char| ch == ',' || ch == '，' || ch.is_whitespace())
        .filter(|item| !item.is_empty())
    {
        if bases.len() >= MAX_STRUCTURE_SAMPLES {
            return Err(Error::Invalid(format!(
                "最多同时比较 {MAX_STRUCTURE_SAMPLES} 个样本"
            )));
        }
        bases.push(parse_address(item)?);
    }
    Ok(bases)
}

impl StructureView {
    pub(super) fn sample_table(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
        bases: &[u64],
    ) -> Option<StructureAction> {
        let multiple = bases.len() > 1;
        let show_differences = multiple && self.differences_only && image.is_some();
        let fields = self.viewed_fields();
        let mut selected = self.selected;
        let rows: Vec<_> = fields
            .iter()
            .enumerate()
            .filter(|(_, field)| {
                field.name.contains(self.field_filter.trim())
                    && (!show_differences
                        || image.is_some_and(|source| {
                            !matches!(field_match(source, bases, field), Ok(FieldMatch::Same))
                        }))
            })
            .map(|(index, _)| index)
            .collect();
        if rows.is_empty() {
            ui.label(theme::muted("没有符合筛选条件的字段。"));
            return None;
        }
        let mut action = None;
        let mut edit = None;
        let mut expand = None;
        let width = ui.available_width();
        let sample_width = if multiple {
            ((width - 508.0) / bases.len() as f32).max(165.0)
        } else {
            (width - 580.0).max(180.0)
        };
        let area_height = (ui.clip_rect().bottom() - ui.cursor().top() - 80.0).clamp(130.0, 920.0);
        egui::ScrollArea::horizontal()
            .id_salt("structure_samples_horizontal")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (size, name) in [
                        (156.0, "名称"),
                        (83.0, "偏移"),
                        (103.0, "类型"),
                        (51.0, "字节"),
                    ] {
                        cell(ui, size, theme::muted(name));
                    }
                    if multiple {
                        cell(ui, 55.0, theme::muted("比较"));
                        for &base in bases {
                            cell(ui, sample_width, theme::mono(format!("{base:016X}")));
                        }
                    } else {
                        cell(ui, 146.0, theme::muted("地址"));
                        cell(ui, sample_width, theme::muted("数值"));
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("structure_sample_rows")
                    .max_height(area_height)
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                        for position in range {
                            let index = rows[position];
                            let field = &fields[index];
                            let comparison =
                                image.and_then(|image| compare_field(image, bases, field).ok());
                            striped(ui, position, |ui| {
                                let name = if field.name.is_empty() {
                                    "未命名字段"
                                } else {
                                    &field.name
                                };
                                let name_button = ui
                                    .add_sized(
                                        [156.0, ROW_HEIGHT],
                                        egui::Button::selectable(
                                            selected == Some(index),
                                            theme::preview(name, 96).as_ref(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(name);
                                name_button.context_menu(|ui| {
                                    if ui.button("复制字段名称").clicked() {
                                        ui.ctx().copy_text(field.name.clone());
                                        ui.close();
                                    }
                                });
                                if name_button.clicked() {
                                    selected = Some(index);
                                }
                                if name_button.double_clicked() && self.expanded.is_empty() {
                                    edit = Some(index);
                                }
                                cell(ui, 83.0, theme::mono(signed_hex(field.offset)));
                                if let Some(reference) = &field.reference {
                                    let label = if reference.nested {
                                        "展开内嵌"
                                    } else {
                                        "展开指针"
                                    };
                                    if let Some(name) = reference.name() {
                                        let target = if name.is_empty() {
                                            "局部结构"
                                        } else {
                                            name
                                        };
                                        let hint = format!(
                                            "目标 {} · ChildStructStart {}\n只展开当前快照中的一层",
                                            theme::preview(target, 50),
                                            reference.child_start
                                        );
                                        if ui
                                            .add_enabled(
                                                image.is_some(),
                                                egui::Button::new(label)
                                                    .min_size(egui::vec2(103.0, ROW_HEIGHT)),
                                            )
                                            .on_disabled_hover_text("打开快照后可展开结构")
                                            .on_hover_text(hint)
                                            .clicked()
                                        {
                                            expand = Some(index);
                                        }
                                    } else {
                                        cell(
                                            ui,
                                            103.0,
                                            theme::muted(if reference.nested {
                                                "内嵌结构"
                                            } else {
                                                "指针"
                                            }),
                                        )
                                        .on_hover_text("未指定目标结构");
                                    }
                                } else {
                                    let kind = field.value_type.kind();
                                    let ty = match kind {
                                        ce_core::Kind::Custom(format) => format.to_string(),
                                        _ => kind_label(kind).to_owned(),
                                    };
                                    let hint = field.custom_name.as_ref().map_or_else(
                                        || ty.clone(),
                                        |name| format!("{ty} · {name}"),
                                    );
                                    cell(ui, 103.0, theme::muted(ty)).on_hover_text(hint);
                                }
                                cell(ui, 51.0, theme::mono(field.value_type.width().to_string()));
                                let state = comparison.as_ref().map(|row| row.state);
                                if multiple {
                                    let (text, color) = match state {
                                        Some(FieldMatch::Same) => ("相同", theme::MUTED),
                                        Some(FieldMatch::Different) => ("不同", theme::AMBER),
                                        _ => ("缺失", theme::ERROR),
                                    };
                                    cell(ui, 55.0, egui::RichText::new(text).color(color));
                                }
                                let Some(compared) = comparison.as_ref() else {
                                    cell(ui, 146.0, theme::muted("—"));
                                    return;
                                };
                                if !multiple {
                                    let sample = &compared.samples[0];
                                    let address = sample.address.filter(|&address| {
                                        image.is_some_and(|image| image.offset(address).is_ok())
                                    });
                                    if let Some(address) = address {
                                        let label = theme::mono(format!("{address:016X}"));
                                        if ui
                                            .add_sized(
                                                [146.0, ROW_HEIGHT],
                                                egui::Button::new(label).frame(false),
                                            )
                                            .on_hover_text("转到内存")
                                            .clicked()
                                        {
                                            action = Some(StructureAction::Jump(address));
                                        }
                                    } else {
                                        cell(ui, 146.0, theme::muted("—"));
                                    }
                                }
                                for sample in &compared.samples {
                                    if let Some(value) = sample_cell(
                                        ui,
                                        sample_width,
                                        field,
                                        sample,
                                        multiple && compared.state == FieldMatch::Different,
                                    ) {
                                        action = Some(value);
                                    }
                                }
                            });
                        }
                    });
                // The floating horizontal bar must never cover the final cell.
                ui.add_space(12.0);
            });
        self.selected = selected;
        if let (Some(index), Some(image)) = (expand, image) {
            self.expand(image, index);
        } else if let Some(index) = edit {
            self.edit(index, false);
        }
        action
    }
}

fn sample_cell(
    ui: &mut egui::Ui,
    width: f32,
    field: &StructureField,
    sample: &StructureRow,
    changed: bool,
) -> Option<StructureAction> {
    let (Some(address), Some(value)) = (sample.address, sample.value.as_ref()) else {
        cell(
            ui,
            width,
            egui::RichText::new("无法读取").color(theme::ERROR),
        )
        .on_hover_text(sample.error.as_deref().unwrap_or("无数据"));
        return None;
    };
    let preview = theme::preview(value, 120);
    let text = theme::mono(preview.as_ref()).color(if changed { theme::AMBER } else { theme::INK });
    let response = ui
        .add_sized(
            [width, ROW_HEIGHT],
            egui::Label::new(text)
                .truncate()
                .sense(egui::Sense::click()),
        )
        .on_hover_text(format!(
            "{address:016X}\n{preview}\n单击转到内存，右键可加入地址表。"
        ));
    let mut action = response.clicked().then_some(StructureAction::Jump(address));
    response.context_menu(|ui| {
        if ui.button("复制完整值").clicked() {
            ui.ctx().copy_text(value.clone());
            ui.close();
        }
        if ui.button("复制地址").clicked() {
            ui.ctx().copy_text(format!("{address:X}"));
            ui.close();
        }
        if ui.button("加入地址表").clicked() {
            action = Some(StructureAction::Watch(
                address,
                field.value_type,
                field.name.clone(),
            ));
            ui.close();
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::parse_bases;

    #[test]
    fn samples_allow_multiple_separators_and_bound_columns() {
        assert_eq!(
            parse_bases("100", "180 200, 280，300").unwrap(),
            [0x100, 0x180, 0x200, 0x280, 0x300]
        );
        assert!(parse_bases("100", "1 2 3 4 5 6 7 8").is_err());
        assert!(parse_bases("100", "xyz").is_err());
    }
}
