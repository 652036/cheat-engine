use super::{BinaryResult, feedback};
use crate::theme;
use ce_core::{BinaryInfo, BinarySection, Error, Result, parse_address};
use eframe::egui;
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Location {
    pub(super) section: usize,
    pub(super) address: u64,
    pub(super) offset: u64,
}

impl Location {
    pub(super) fn from_section(section: &BinarySection, index: usize) -> Option<Self> {
        let address = section.address;
        let offset = section.offset_for_address(address)?;
        Some(Self {
            section: index,
            address,
            offset,
        })
    }

    pub(super) fn at_address(info: &BinaryInfo, address: u64) -> Result<Self> {
        let offset = info.offset_for_address(address)?;
        Self::from_pair(info, address, offset)
    }

    fn at_offset(info: &BinaryInfo, offset: u64) -> Result<Self> {
        let address = info.address_for_offset(offset)?;
        Self::from_pair(info, address, offset)
    }

    pub(super) fn from_pair(info: &BinaryInfo, address: u64, offset: u64) -> Result<Self> {
        let section = info
            .sections
            .iter()
            .position(|section| section.offset_for_address(address) == Some(offset))
            .ok_or_else(|| Error::Invalid("没有包含此位置的文件节区".into()))?;
        Ok(Self {
            section,
            address,
            offset,
        })
    }
}

impl BinaryResult {
    pub(super) fn select(&mut self, location: Result<Location>) {
        match location {
            Ok(location) => {
                self.current = Some(location);
                self.location_error = None;
                self.sync_location();
            }
            Err(error) => self.location_error = Some(error.to_string()),
        }
    }

    fn sync_location(&mut self) {
        if let Some(location) = self.current {
            self.location_input = format!(
                "{:X}",
                if self.use_offset {
                    location.offset
                } else {
                    location.address
                }
            );
        }
    }

    pub(super) fn navigation(
        &mut self,
        ui: &mut egui::Ui,
        same_source: bool,
    ) -> (Option<usize>, Option<u64>) {
        let mut extract = None;
        let mut jump = None;
        ui.horizontal_wrapped(|ui| {
            let change = ui
                .selectable_value(&mut self.use_offset, false, "虚拟地址")
                .changed()
                | ui.selectable_value(&mut self.use_offset, true, "文件偏移")
                    .changed();
            if change {
                self.sync_location();
            }
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.location_input)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("十六进制")
                    .char_limit(18)
                    .desired_width(144.0),
            );
            if theme::primary(ui, "定位").clicked()
                || input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                let location = parse_address(&self.location_input).and_then(|value| {
                    if self.use_offset {
                        Location::at_offset(&self.info, value)
                    } else {
                        Location::at_address(&self.info, value)
                    }
                });
                self.select(location);
            }
            if ui
                .add_enabled(self.info.entry_point != 0, egui::Button::new("入口位置"))
                .clicked()
            {
                self.select(Location::at_address(&self.info, self.info.entry_point));
            }
            if let Some(cursor) = self.current {
                ui.separator();
                ui.menu_button("复制", |ui| {
                    for (label, value) in
                        [("虚拟地址", cursor.address), ("文件偏移", cursor.offset)]
                    {
                        if ui.button(label).clicked() {
                            ui.ctx().copy_text(format!("{value:X}"));
                            ui.close();
                        }
                    }
                });
                if same_source
                    && ui
                        .button("查看原始字节")
                        .on_hover_text("在当前快照中转到此文件偏移")
                        .clicked()
                {
                    jump = Some(cursor.offset);
                }
                if ui
                    .button("载入整个节区")
                    .on_hover_text("以节区虚拟地址作为基址，载入有文件数据的部分")
                    .clicked()
                {
                    extract = Some(cursor.section);
                }
            }
        });
        if let Some(error) = &self.location_error {
            feedback(ui, error);
        }
        if let Some(cursor) = self.current {
            let section = &self.info.sections[cursor.section];
            let delta = cursor.address - section.address;
            let remain = section.file_size.unwrap_or_default().min(section.size) - delta;
            let bytes = &self.source.bytes()[cursor.offset as usize..][..remain.min(32) as usize];
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::mono(format!(
                    "{} + {:X}",
                    theme::preview(&section.name, 22),
                    delta
                )))
                .on_hover_text(&section.name);
                ui.separator();
                ui.label(theme::muted(if section.mapped {
                    "虚拟地址"
                } else {
                    "节内地址"
                }));
                ui.label(theme::mono(format!("{:016X}", cursor.address)));
                ui.label(theme::muted("文件偏移"));
                ui.label(theme::mono(format!("{:08X}", cursor.offset)));
            });
            for (index, line) in bytes.chunks(16).enumerate() {
                let address = cursor.address + (index * 16) as u64;
                let mut raw = String::new();
                for byte in line {
                    let _ = write!(raw, "{byte:02X} ");
                }
                let ascii: String = line
                    .iter()
                    .map(|&byte| {
                        if (32..=126).contains(&byte) {
                            byte as char
                        } else {
                            '.'
                        }
                    })
                    .collect();
                ui.label(theme::mono(format!("{address:016X}   {raw:48}  {ascii}")));
            }
        } else {
            ui.label(theme::muted("此文件没有可预览的节区字节。"));
        }
        (extract, jump)
    }
}
