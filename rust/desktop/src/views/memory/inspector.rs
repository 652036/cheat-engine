//! All display-only interpretations read from the start of the current selection.
use super::{MemoryView, editor::number_preview, text_kinds};
use crate::theme;
use ce_core::{Kind, Snapshot, ValueType};
use eframe::egui;

impl MemoryView {
    pub(super) fn inspect(&mut self, ui: &mut egui::Ui, image: &Snapshot) {
        let (address, selected) = self.selection().unwrap_or((image.base(), 1));
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "数值解释");
                ui.label(theme::mono(format!("{address:016X}")));
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.hex, "整数十六进制");
                ui.checkbox(&mut self.big_endian_preview, "大端预览")
                    .on_hover_text("只切换内置数值的预览顺序。自定义数值按所选格式读写。");
            });
            let width =
                (ui.available_width() - 46.0) / if self.reference.is_some() { 2.0 } else { 1.0 };
            egui::Grid::new("memory_interpretations")
                .min_col_width(0.0)
                .min_row_height(0.0)
                .striped(true)
                .spacing([5.0, 2.0])
                .show(ui, |ui| {
                    if self.reference.is_some() {
                        for title in ["类型", "当前", "参照"] {
                            ui.label(theme::muted(title));
                        }
                        ui.end_row();
                    }
                    for (kind, label) in [
                        (Kind::U8, "U8"),
                        (Kind::I8, "I8"),
                        (Kind::U16, "U16"),
                        (Kind::I16, "I16"),
                        (Kind::U32, "U32"),
                        (Kind::I32, "I32"),
                        (Kind::U64, "U64"),
                        (Kind::I64, "I64"),
                        (Kind::F32, "F32"),
                        (Kind::F64, "F64"),
                    ]
                    .into_iter()
                    .chain(
                        matches!(self.ty.kind, Kind::Custom(_)).then_some((self.ty.kind, "自定")),
                    ) {
                        let ty = ValueType::new(kind, 1).expect("numeric type");
                        let current = image.read(address, ty.width()).ok();
                        let other = self
                            .reference
                            .as_ref()
                            .and_then(|reference| reference.read(address, ty.width()).ok());
                        let different = self.reference.is_some() && current != other;
                        ui.label(theme::muted(label))
                            .on_hover_text(kind.to_string());
                        for bytes in
                            std::iter::once(current).chain(self.reference.as_ref().map(|_| other))
                        {
                            let exact = bytes
                                .and_then(|data| {
                                    numeric(ty, data, self.hex, self.big_endian_preview)
                                })
                                .unwrap_or_else(|| "—".into());
                            let preview = number_preview(kind, &exact);
                            let text = theme::mono(preview).color(if different {
                                theme::AMBER
                            } else {
                                theme::INK
                            });
                            let response = ui
                                .add_sized(
                                    [width, 18.0],
                                    egui::Label::new(text)
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(&exact);
                            response.context_menu(|ui| {
                                if ui.button("复制完整值").clicked() {
                                    ui.ctx().copy_text(exact.clone());
                                    ui.close();
                                }
                            });
                        }
                        ui.end_row();
                    }
                });
        });
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut kind = self.text_preview.unwrap_or(Kind::Utf8);
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "文本预览");
                let label = text_kinds()
                    .find(|(option, _)| *option == kind)
                    .map_or("UTF-8", |(_, text)| text);
                egui::ComboBox::from_id_salt("memory_preview_encoding")
                    .width(114.0)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (option, label) in text_kinds() {
                            ui.selectable_value(&mut kind, option, label);
                        }
                    });
                self.text_preview = Some(kind);
                if let Ok(byte) = image.read(address, 1) {
                    ui.label(theme::mono(format!("{:08b}", byte[0])))
                        .on_hover_text("首字节位模式，高位在左");
                }
            });
            let available = (image.last() - address + 1) as usize;
            let len = if selected > 1 {
                selected.min(128)
            } else {
                available.min(64)
            };
            let units = if kind == Kind::Utf16 { len / 2 } else { len };
            let result = ValueType::new(kind, units)
                .and_then(|ty| ty.format(image.read(address, ty.width())?, false));
            let text = match result {
                Ok(value) if value.is_empty() => "空字符串".to_owned(),
                Ok(value) => value.escape_debug().to_string(),
                Err(_) => "所选字节无法按此编码完整解码。".to_owned(),
            };
            ui.add_sized(
                [ui.available_width(), 20.0],
                egui::Label::new(theme::mono(&text)).truncate(),
            )
            .on_hover_text(text);
            let mode = if selected > 1 {
                "选区"
            } else {
                "从光标开始"
            };
            ui.label(theme::muted(format!("{mode} · 最多 {len} 字节 · 遇零终止")));
        });
    }
}

fn numeric(ty: ValueType, bytes: &[u8], hex: bool, big_endian: bool) -> Option<String> {
    if matches!(ty.kind(), Kind::Custom(_)) {
        return ty.format(bytes, hex).ok();
    }
    let mut scratch = [0; 8];
    let value = scratch.get_mut(..ty.width())?;
    value.copy_from_slice(bytes);
    if big_endian {
        value.reverse();
    }
    ty.format(value, hex && ty.kind().is_int()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_order_preview_does_not_modify_source() {
        let ty = ValueType::new(Kind::U32, 1).unwrap();
        let data = [0x12, 0x34, 0x56, 0x78];
        assert_eq!(numeric(ty, &data, true, true).as_deref(), Some("12345678"));
        assert_eq!(numeric(ty, &data, true, false).as_deref(), Some("78563412"));
    }
}
