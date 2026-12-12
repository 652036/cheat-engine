use super::{MAX_PATCH_BYTES, MemoryView};
use crate::{theme, views::feedback};
use ce_core::{Error, Kind, Patch, Snapshot, ValueType};
use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditFocus {
    Raw,
    Text,
}

impl MemoryView {
    pub(super) fn begin_edit(&mut self, image: &Snapshot, text: bool) {
        let Some((address, length)) = self.selection() else {
            return;
        };
        if length > MAX_PATCH_BYTES {
            self.message = format!("快速编辑最多 {MAX_PATCH_BYTES} 字节");
            return;
        }
        let Ok(bytes) = image.read(address, length) else {
            return;
        };
        if text {
            let Ok(ty) = ValueType::new(Kind::Utf8, length) else {
                return;
            };
            self.value_input = ty.format(bytes, false).unwrap_or_default();
            self.ty = ty.into();
            self.edit_focus = Some(EditFocus::Text);
        } else {
            let Ok(ty) = ValueType::new(Kind::Bytes, length) else {
                return;
            };
            self.raw_input = ty.format(bytes, false).unwrap_or_default();
            self.edit_focus = Some(EditFocus::Raw);
        }
        self.message.clear();
    }

    pub(super) fn edit_panel(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        can_edit: bool,
        can_write: impl Fn(u64, usize) -> bool,
    ) -> Option<Patch> {
        let address = self.start_or(image.base());
        let mut result = None;
        let selected = self.selection().map_or(1, |(_, length)| length);
        let validate = |length| -> ce_core::Result<()> {
            if selected > 1 && length > selected {
                return Err(Error::Invalid(format!(
                    "写入内容超过选区的 {selected} 个字节"
                )));
            }
            image.read(address, length)?;
            Ok(())
        };
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(ui, "编辑所选地址");
                ui.label(theme::mono(format!("{address:016X}")));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("原始字节");
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.raw_input)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(145.0)
                        .hint_text("例如 64 00 00 00")
                        .char_limit(MAX_PATCH_BYTES * 3),
                );
                if self.edit_focus == Some(EditFocus::Raw) {
                    super::navigation::focus_text(ui, &input, &self.raw_input);
                    self.edit_focus = None;
                }
                let bytes = self
                    .raw_input
                    .bytes()
                    .filter(|byte| !byte.is_ascii_whitespace())
                    .count()
                    .div_ceil(2)
                    .max(1);
                let writable = can_write(address, bytes);
                if ui
                    .add_enabled(
                        writable && !self.raw_input.trim().is_empty(),
                        egui::Button::new("写入字节"),
                    )
                    .on_disabled_hover_text("该地址范围暂不可写。")
                    .clicked()
                    || (writable && super::navigation::submitted(ui, &input))
                {
                    result = Some(parse_hex_patch(&self.raw_input).and_then(|bytes| {
                        validate(bytes.len())?;
                        Ok(Patch { address, bytes })
                    }));
                }
            });
            if selected > 1 {
                ui.horizontal_wrapped(|ui| {
                    let ready = can_write(address, selected)
                        && selected <= MAX_FILL_BYTES
                        && !self.raw_input.trim().is_empty();
                    if ui
                        .add_enabled(ready, egui::Button::new("循环填充选区"))
                        .on_hover_text("按顺序重复原始字节。长度必须整除选区大小。")
                        .on_disabled_hover_text("请填写重复字节，并选择可写的 1 MiB 以内的范围。")
                        .clicked()
                    {
                        result = Some(
                            validate(selected)
                                .and_then(|()| fill_pattern(&self.raw_input, selected))
                                .map(|bytes| Patch { address, bytes }),
                        );
                    }
                    ui.label(theme::muted(format!("共 {selected} 字节")));
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("按类型写入");
                self.ty.ui(ui, "memory_edit_type", false);
                if self.ty.kind.is_int() || matches!(self.ty.kind, Kind::Bits | Kind::Custom(_)) {
                    ui.checkbox(&mut self.hex, "十六进制");
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("新值");
                let value_width = (ui.available_width() - 190.0).clamp(85.0, 146.0);
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.value_input)
                        .desired_width(value_width)
                        .hint_text("输入新值")
                        .char_limit(65_536),
                );
                if self.edit_focus == Some(EditFocus::Text) {
                    super::navigation::focus_text(ui, &input, &self.value_input);
                    self.edit_focus = None;
                }
                if theme::quiet(ui, "读取当前值").clicked() {
                    match self.ty.value_type().and_then(|ty| {
                        image.read(address, ty.width()).and_then(|bytes| {
                            ty.format(
                                bytes,
                                self.hex
                                    && (ty.kind().is_int()
                                        || matches!(ty.kind(), Kind::Bits | Kind::Custom(_))),
                            )
                        })
                    }) {
                        Ok(value) => {
                            self.value_input = value;
                            self.message.clear();
                        }
                        Err(error) => self.message = format!("读取失败：{error}"),
                    }
                }
                let writable = self
                    .ty
                    .value_type()
                    .is_ok_and(|ty| can_write(address, ty.width()));
                if ui
                    .add_enabled(writable, egui::Button::new("写入数值"))
                    .on_disabled_hover_text("该类型的数据范围暂不可写。")
                    .clicked()
                    || (writable
                        && !self.value_input.is_empty()
                        && super::navigation::submitted(ui, &input))
                {
                    result = Some(self.ty.value_type().and_then(|ty| {
                        validate(ty.width())?;
                        let old = image.read(address, ty.width())?;
                        let hex = self.hex
                            && (ty.kind().is_int()
                                || matches!(ty.kind(), Kind::Bits | Kind::Custom(_)));
                        let bytes = ty.encode(&self.value_input, old, hex)?;
                        Ok(Patch { address, bytes })
                    }));
                }
            });
            if !can_edit {
                ui.label(theme::muted("当前数据源暂不可写。"));
            }
            if let Some(Err(error)) = &result {
                self.message = format!("无法写入：{error}");
            } else if result.is_some() {
                self.message.clear();
            }
            if !self.message.is_empty() {
                feedback(ui, &self.message);
            }
        });
        result.and_then(std::result::Result::ok)
    }
}

pub(super) fn number_preview(kind: Kind, exact: &str) -> String {
    if exact.len() > 19 {
        match kind.storage_kind() {
            Kind::F32 => {
                if let Ok(value) = exact.parse::<f32>() {
                    return format!("{value:.7e}");
                }
            }
            Kind::F64 => {
                if let Ok(value) = exact.parse::<f64>() {
                    return format!("{value:.10e}");
                }
            }
            _ => {}
        }
    }
    exact.to_owned()
}

const MAX_FILL_BYTES: usize = 1024 * 1024;

fn fill_pattern(input: &str, length: usize) -> ce_core::Result<Vec<u8>> {
    if !(1..=MAX_FILL_BYTES).contains(&length) {
        return Err(Error::Invalid(
            "填充选区大小须介于 1 字节与 1 MiB 之间".into(),
        ));
    }
    let pattern = parse_hex_patch(input)?;
    if !length.is_multiple_of(pattern.len()) {
        return Err(Error::Invalid(
            "填充字节序列必须能完整覆盖选区，不能截断最后一组。".into(),
        ));
    }
    Ok(pattern.repeat(length / pattern.len()))
}

fn parse_hex_patch(input: &str) -> ce_core::Result<Vec<u8>> {
    let digits: Vec<u8> = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if digits.is_empty() || !digits.len().is_multiple_of(2) || digits.len() > MAX_PATCH_BYTES * 2 {
        return Err(Error::Invalid(format!(
            "请输入 1 至 {MAX_PATCH_BYTES} 个完整的十六进制字节"
        )));
    }
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let high = char::from(pair[0]).to_digit(16);
            let low = char::from(pair[1]).to_digit(16);
            match high.zip(low) {
                Some((high, low)) => Ok((high * 16 + low) as u8),
                None => Err(Error::Invalid("字节只能包含 0–9 或 A–F".into())),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{number_preview, parse_hex_patch};
    use ce_core::Kind;

    #[test]
    fn patch_parser_rejects_partial_and_wildcard_bytes() {
        assert_eq!(parse_hex_patch("A0 ff\t0102").unwrap(), [160, 255, 1, 2]);
        for invalid in ["", "0", "0x10", "??", "１２"] {
            assert!(parse_hex_patch(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn fill_rejects_partial_patterns_and_oversized_selections() {
        assert_eq!(
            super::fill_pattern("AA 55", 6).unwrap(),
            [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55]
        );
        for length in [0, 3, super::MAX_FILL_BYTES + 1] {
            assert!(super::fill_pattern("A0 7B", length).is_err());
        }
    }

    #[test]
    fn compact_float_values_keep_the_exponent_visible() {
        assert_eq!(
            number_preview(Kind::F32, "-4246914700000000000000"),
            "-4.2469147e21"
        );
        assert_eq!(
            number_preview(Kind::F64, "0.0000000000000000000125"),
            "1.2500000000e-20"
        );
        assert_eq!(
            number_preview(Kind::U64, "18446744073709551615"),
            "18446744073709551615"
        );
    }
}
