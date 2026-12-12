use super::super::super::{feedback, hex_field, signed_hex};
use super::{StructureDraft, StructureView};
use crate::theme;
use ce_core::{Error, Kind, MAX_STRUCTURE_FIELD_BYTES, StructureField, parse_address_offset};
use eframe::egui;

impl StructureView {
    pub(super) fn edit(&mut self, index: usize, duplicate: bool) {
        let Some(field) = self.fields.get(index) else {
            return;
        };
        let offset = if duplicate {
            field.offset.saturating_add(field.value_type.width() as i64)
        } else {
            field.offset
        };
        self.draft = Some(StructureDraft {
            custom_name: field.custom_name.clone(),
            reference: field.reference.clone(),
            index: (!duplicate).then_some(index),
            name: field.name.clone(),
            offset: signed_hex(offset),
            ty: field.value_type.into(),
            show_hex: field.show_hex,
            error: None,
        });
    }

    pub(super) fn draft_dialog(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.draft else { return };
        let mut open = true;
        if let Some(field) = draft.window(ctx, &mut open) {
            let replace = draft.index;
            self.before_field_change();
            let index = if let Some(index) = replace {
                self.fields[index] = field;
                index
            } else {
                self.fields.push(field);
                self.fields.len() - 1
            };
            self.selected = Some(index);
            open = false;
        }
        if !open {
            self.draft = None;
        }
    }
}
impl StructureDraft {
    fn window(&mut self, ctx: &egui::Context, open: &mut bool) -> Option<StructureField> {
        let mut result = None;
        let mut cancel = false;
        let title = if self.index.is_some() {
            "编辑结构字段"
        } else {
            "新增结构字段"
        };
        let response = egui::Modal::new(egui::Id::new("structure_field")).show(ctx, |ui| {
            ui.set_min_width(338.0);
            theme::section(ui, title);
            ui.separator();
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
                    if let Some(name) = &self.custom_name {
                        ui.label("原类型名");
                        ui.label(theme::preview(name, 40).as_ref())
                            .on_hover_text(name);
                        ui.end_row();
                    }
                    ui.label("数据类型");
                    if let Some(reference) = &self.reference {
                        let label = if reference.nested {
                            "内嵌结构"
                        } else {
                            "指针"
                        };
                        let target = reference.name().unwrap_or("未指定目标");
                        ui.label(format!("{label} · {}", theme::preview(target, 30)))
                            .on_hover_text(target);
                    } else {
                        ui.horizontal(|ui| self.ty.ui(ui, "structure_type", false));
                    }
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
        if cancel || response.should_close() {
            *open = false;
        }
        result
    }

    fn field(&self) -> ce_core::Result<StructureField> {
        let offset = parse_address_offset(&self.offset)?;
        if i32::try_from(offset).is_err() {
            return Err(Error::Invalid("CSX 有符号偏移须在 32 位范围内".into()));
        }
        if self.name.len() > 4096 {
            return Err(Error::Invalid("字段名超过 4096 字节".into()));
        }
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
            reference: self.reference.clone(),
            custom_name: if matches!(self.ty.kind, Kind::Custom(_)) {
                self.custom_name.clone()
            } else {
                None
            },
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
