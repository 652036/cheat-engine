use ce_core::{Error, Kind, Patch, Snapshot, ValueType, parse_address};
use eframe::egui::{self, Key, Modifiers};

use crate::{Studio, theme};

use super::{TypeInput, empty, feedback, hex_field};

const MAX_PATCH_BYTES: usize = 4096;

#[derive(Default)]
pub(super) struct MemoryView {
    selected: Option<u64>,
    address_input: String,
    raw_input: String,
    value_input: String,
    ty: TypeInput,
    hex: bool,
    message: String,
}

impl Studio {
    pub(crate) fn memory_view(&mut self, ui: &mut egui::Ui) {
        let Some(image) = self.editor.as_ref().map(|editor| editor.image().clone()) else {
            empty(
                ui,
                "尚未打开快照",
                "打开快照、载入教程或连接协作调试缓冲区后，即可查看字节与数值。",
            );
            return;
        };
        let can_edit = self.can_apply_patches();
        let mut state = std::mem::take(&mut self.views.memory);
        if let Some(address) = self.jump_address.take() {
            if image.offset(address).is_ok() {
                state.select(address);
            } else {
                state.message = "要跳转的地址不在当前快照范围内。".into();
            }
        }
        if state
            .selected
            .is_none_or(|address| image.offset(address).is_err())
        {
            state.select(image.base());
        }

        let width = ui.available_width();
        let side_width = (width * 0.34).clamp(332.0, 392.0);
        let split = width >= 770.0;
        let columns = if split && width - side_width < 674.0 {
            8
        } else {
            16
        };
        let rows = ((ui.available_height() - 185.0) / 25.0)
            .floor()
            .clamp(8.0, 16.0) as usize;
        let page_bytes = columns * rows;
        let mut patch = None;
        state.navigation(ui, &image, page_bytes);
        ui.add_space(9.0);
        egui::ScrollArea::vertical()
            .id_salt("memory_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let writeable = |address, len| {
                    self.live
                        .as_ref()
                        .map_or(can_edit, |_| self.can_write_range(address, len))
                };
                if split {
                    ui.horizontal_top(|ui| {
                        let gutter = ui.spacing().item_spacing.x;
                        ui.allocate_ui_with_layout(
                            egui::vec2(width - side_width - gutter, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                state.byte_grid(ui, &image, columns, page_bytes);
                            },
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(side_width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                patch = state.edit_panel(ui, &image, can_edit, writeable);
                                ui.add_space(9.0);
                                state.inspect(ui, &image);
                            },
                        );
                    });
                } else {
                    patch = state.edit_panel(ui, &image, can_edit, writeable);
                    ui.add_space(9.0);
                    state.byte_grid(ui, &image, columns, page_bytes);
                    ui.add_space(9.0);
                    state.inspect(ui, &image);
                }
            });
        self.views.memory = state;
        if let Some(patch) = patch {
            match self.apply_patches(vec![patch]) {
                Ok(true) => {
                    self.views.memory.raw_input.clear();
                    self.views.memory.value_input.clear();
                    if self.live.is_none() {
                        self.notice("快照字节已修改");
                    }
                }
                Ok(false) => self.notice("字节内容与当前快照一致"),
                Err(error) => self.views.memory.message = format!("写入失败：{error}"),
            }
        }
    }
}

impl MemoryView {
    fn select(&mut self, address: u64) {
        if self.selected != Some(address) {
            self.raw_input.clear();
            self.value_input.clear();
        }
        self.selected = Some(address);
        self.address_input = format!("{address:016X}");
        self.message.clear();
    }

    fn navigation(&mut self, ui: &mut egui::Ui, image: &Snapshot, page_bytes: usize) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let offset = self
                .selected
                .and_then(|address| image.offset(address).ok())
                .unwrap_or(0);
            let page = offset / page_bytes;
            let pages = image.len().div_ceil(page_bytes);
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "快照内存");
                ui.separator();
                ui.label("地址");
                let address = ui.add(hex_field(&mut self.address_input, "十六进制地址", 144.0));
                if ui.is_enabled()
                    && ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::G))
                {
                    address.request_focus();
                }
                if theme::primary(ui, "跳转")
                    .on_hover_text("Ctrl+G 聚焦地址")
                    .clicked()
                    || (ui.is_enabled()
                        && address.lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter)))
                {
                    match parse_address(&self.address_input)
                        .and_then(|address| image.offset(address).map(|_| address))
                    {
                        Ok(address) => self.select(address),
                        Err(error) => self.message = format!("无法跳转：{error}"),
                    }
                }
                ui.separator();
                if ui
                    .add_enabled(page > 0, egui::Button::new("上一页"))
                    .clicked()
                {
                    self.select(image.base() + ((page - 1) * page_bytes) as u64);
                }
                if ui
                    .add_enabled(page + 1 < pages, egui::Button::new("下一页"))
                    .clicked()
                {
                    self.select(image.base() + ((page + 1) * page_bytes) as u64);
                }
                ui.label(theme::muted(format!("第 {} / {} 页", page + 1, pages)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(theme::mono(format!(
                        "{:X}–{:X}",
                        image.base(),
                        image.last()
                    )));
                });
            });
        });
    }

    fn byte_grid(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        columns: usize,
        page_bytes: usize,
    ) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let selected = self.selected.unwrap_or(image.base());
            let offset = (selected - image.base()) as usize;
            let start = offset / page_bytes * page_bytes;
            let end = (start + page_bytes).min(image.len());
            let ascii_width = 8.0 * columns as f32;
            ui.horizontal(|ui| {
                theme::section(ui, "十六进制");
                ui.label(theme::muted(format!("{} 字节", end - start)));
            });
            ui.add_space(5.0);
            egui::ScrollArea::horizontal()
                .id_salt("memory_hex")
                .show(ui, |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(2.0, 1.0);
                    egui::Grid::new("memory_grid")
                        .spacing([3.0, 2.0])
                        .min_col_width(0.0)
                        .min_row_height(0.0)
                        .striped(true)
                        .show(ui, |ui| {
                            ui.add_sized([127.0, 24.0], egui::Label::new(theme::muted("地址")));
                            grid_gap(ui, 24.0, 5.0);
                            for column in 0..columns {
                                if column > 0 && column % 4 == 0 {
                                    grid_gap(ui, 24.0, 3.0);
                                }
                                ui.add_sized(
                                    [20.0, 24.0],
                                    egui::Label::new(
                                        theme::mono(format!("{column:X}")).color(theme::MUTED),
                                    ),
                                );
                            }
                            grid_gap(ui, 24.0, 5.0);
                            ui.add_sized(
                                [ascii_width, 24.0],
                                egui::Label::new(theme::muted("ASCII")),
                            );
                            ui.end_row();
                            for (row, bytes) in
                                image.bytes()[start..end].chunks(columns).enumerate()
                            {
                                let address = image.base() + (start + row * columns) as u64;
                                ui.add_sized(
                                    [127.0, 23.0],
                                    egui::Label::new(
                                        theme::mono(format!("{address:016X}")).color(theme::MUTED),
                                    ),
                                );
                                grid_gap(ui, 23.0, 5.0);
                                let mut ascii = String::with_capacity(columns);
                                for column in 0..columns {
                                    if column > 0 && column % 4 == 0 {
                                        grid_gap(ui, 23.0, 3.0);
                                    }
                                    let Some(byte) = bytes.get(column) else {
                                        ui.add_sized([20.0, 22.0], egui::Label::new(""));
                                        continue;
                                    };
                                    let address = address + column as u64;
                                    let is_selected = address == selected;
                                    let color = if is_selected {
                                        egui::Color32::WHITE
                                    } else {
                                        theme::INK
                                    };
                                    let button = egui::Button::new(
                                        theme::mono(format!("{byte:02X}")).color(color),
                                    )
                                    .small()
                                    .min_size(egui::vec2(20.0, 22.0));
                                    let button = if is_selected {
                                        button.fill(theme::ACCENT)
                                    } else {
                                        button.frame(false)
                                    };
                                    if ui
                                        .add(button)
                                        .on_hover_text(format!("地址 {address:016X}"))
                                        .clicked()
                                    {
                                        self.select(address);
                                    }
                                    ascii.push(if byte.is_ascii_graphic() || *byte == b' ' {
                                        char::from(*byte)
                                    } else {
                                        '.'
                                    });
                                }
                                grid_gap(ui, 23.0, 5.0);
                                ui.add_sized(
                                    [ascii_width, 23.0],
                                    egui::Label::new(theme::mono(ascii).color(theme::MUTED)),
                                );
                                ui.end_row();
                            }
                        });
                });
        });
    }

    fn inspect(&mut self, ui: &mut egui::Ui, image: &Snapshot) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let address = self.selected.unwrap_or(image.base());
            theme::section(ui, "数值解释");
            ui.horizontal(|ui| {
                ui.label(theme::mono(format!("{address:016X}")));
                ui.label(theme::muted("小端序"));
            });
            ui.add_space(5.0);
            let value_width = (ui.available_width() - 45.0).max(162.0);
            egui::Grid::new("memory_interpretations")
                .min_col_width(0.0)
                .min_row_height(0.0)
                .striped(true)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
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
                    ] {
                        let value = ValueType::new(kind, 1).and_then(|ty| {
                            image
                                .read(address, ty.width())
                                .and_then(|bytes| ty.format(bytes, self.hex && kind.is_int()))
                        });
                        ui.label(theme::muted(label));
                        let exact = value.unwrap_or_else(|_| "—".into());
                        let preview = number_preview(kind, &exact);
                        let response = ui
                            .add_sized(
                                [value_width, 19.0],
                                egui::Label::new(theme::mono(preview))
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
                        ui.end_row();
                    }
                });
            ui.add_space(4.0);
            ui.checkbox(&mut self.hex, "整数使用十六进制");
        });
    }

    fn edit_panel(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        can_edit: bool,
        can_write: impl Fn(u64, usize) -> bool,
    ) -> Option<Patch> {
        let address = self.selected.unwrap_or(image.base());
        let mut result = None;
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
                    || (writable
                        && input.lost_focus()
                        && ui.input(|input| input.key_pressed(Key::Enter)))
                {
                    result = Some(parse_hex_patch(&self.raw_input).and_then(|bytes| {
                        image.read(address, bytes.len())?;
                        Ok(Patch { address, bytes })
                    }));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("按类型写入");
                self.ty.ui(ui, "memory_edit_type", false);
                if self.ty.kind.is_int() || self.ty.kind == Kind::Bits {
                    ui.checkbox(&mut self.hex, "十六进制");
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("新值");
                ui.add(
                    egui::TextEdit::singleline(&mut self.value_input)
                        .desired_width(146.0)
                        .hint_text("输入新值")
                        .char_limit(65_536),
                );
                if theme::quiet(ui, "读取当前值").clicked() {
                    match self.ty.value_type().and_then(|ty| {
                        image.read(address, ty.width()).and_then(|bytes| {
                            ty.format(
                                bytes,
                                self.hex && (ty.kind().is_int() || ty.kind() == Kind::Bits),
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
                {
                    result = Some(self.ty.value_type().and_then(|ty| {
                        let old = image.read(address, ty.width())?;
                        let hex = self.hex && (ty.kind().is_int() || ty.kind() == Kind::Bits);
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

fn grid_gap(ui: &mut egui::Ui, height: f32, width: f32) {
    ui.add_sized([width, height], egui::Label::new(""));
}

fn number_preview(kind: Kind, exact: &str) -> String {
    if exact.len() > 19 {
        match kind {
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
