use super::super::{ROW_HEIGHT, cell, labels, striped};
use super::{BinaryResult, Location};
use crate::theme;
use ce_core::Error;
use eframe::egui;

fn optional_hex(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:X}"))
}

impl BinaryResult {
    fn filter_rows(&mut self) {
        let name = self.filter.trim();
        self.rows.clear();
        if self.show_symbols {
            self.rows.extend(
                self.symbols
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.name.contains(name))
                    .map(|(index, _)| index),
            );
        } else {
            self.rows.extend(
                self.info
                    .sections
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.name.contains(name))
                    .map(|(index, _)| index),
            );
        }
    }

    pub(super) fn table(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let sections = format!("节区 ({})", self.info.sections.len());
            let symbols = format!("符号 ({})", self.symbols.entries.len());
            let mut changed = ui
                .selectable_value(&mut self.show_symbols, false, sections)
                .changed();
            changed |= ui
                .selectable_value(&mut self.show_symbols, true, symbols)
                .changed();
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .char_limit(256)
                        .desired_width(195.0)
                        .hint_text("名称过滤 · 区分大小写"),
                )
                .changed();
            if changed {
                self.filter_rows();
            }
            ui.label(theme::muted(format!("{} 项", self.rows.len())));
            if self.show_symbols {
                if self.symbols.truncated {
                    ui.label(egui::RichText::new("已达符号上限").color(theme::AMBER));
                }
                if self.symbols.omitted_names > 0 {
                    ui.label(theme::muted(format!(
                        "略过 {} 个无有效名称的符号",
                        self.symbols.omitted_names
                    )));
                }
            }
        });
        if self.show_symbols
            && let Some(error) = &self.symbol_error
        {
            super::feedback(ui, error);
            return;
        }
        if self.rows.is_empty() {
            let message = if self.show_symbols && self.symbols.entries.is_empty() {
                "没有可显示的内置符号。不会加载调试服务器、外部符号文件或程序。"
            } else {
                "没有匹配的项目。"
            };
            ui.label(theme::muted(message));
            return;
        }
        let columns = [
            (ui.available_width() - 638.0).max(102.0),
            146.0,
            110.0,
            110.0,
            105.0,
            96.0,
        ];
        let heading = if self.show_symbols {
            ["符号名称", "虚拟地址", "长度", "文件偏移", "来源", "类型"]
        } else {
            [
                "节区名称",
                "虚拟地址",
                "虚拟长度",
                "文件偏移",
                "文件长度",
                "类型",
            ]
        };
        labels(ui, &columns, heading);
        let mut select = None;
        let max_height = (ui.clip_rect().bottom() - ui.cursor().top() - 34.0).clamp(135.0, 980.0);
        egui::ScrollArea::vertical()
            .id_salt(("binary_table", self.show_symbols))
            .max_height(max_height)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, self.rows.len(), |ui, range| {
                for row in range {
                    let index = self.rows[row];
                    let (name, address, size, offset, extra, kind, selected) = if self.show_symbols
                    {
                        let item = &self.symbols.entries[index];
                        let source = if item.kind == "Export" {
                            "PE 导出"
                        } else if item.dynamic {
                            "动态表"
                        } else {
                            "符号表"
                        };
                        (
                            item.name.as_str(),
                            item.address,
                            item.size,
                            item.file_offset,
                            source.to_owned(),
                            item.kind.as_str(),
                            self.current.is_some_and(|value| {
                                value.address == item.address
                                    && Some(value.offset) == item.file_offset
                            }),
                        )
                    } else {
                        let item = &self.info.sections[index];
                        (
                            item.name.as_str(),
                            item.address,
                            item.size,
                            item.file_offset,
                            optional_hex(item.file_size),
                            item.kind.as_str(),
                            self.current.is_some_and(|value| value.section == index),
                        )
                    };
                    striped(ui, row, |ui| {
                        let label = if name.is_empty() {
                            format!("#{index}")
                        } else {
                            name.to_owned()
                        };
                        let response = ui.add_sized(
                            [columns[0], ROW_HEIGHT],
                            egui::Button::selectable(selected, theme::mono(&label)).truncate(),
                        );
                        if response
                            .on_hover_text(format!("{index} · {label}\n点击预览此位置的文件字节"))
                            .clicked()
                        {
                            let location = if self.show_symbols {
                                offset
                                    .ok_or_else(|| Error::Invalid("符号没有对应的文件字节".into()))
                                    .and_then(|offset| {
                                        Location::from_pair(&self.info, address, offset)
                                    })
                            } else {
                                Location::from_section(&self.info.sections[index], index)
                                    .ok_or_else(|| Error::Invalid("该节区没有已存储的字节".into()))
                            };
                            select = Some(location);
                        }
                        cell(ui, columns[1], theme::mono(format!("{address:016X}")));
                        cell(ui, columns[2], theme::mono(format!("{size:X}")))
                            .on_hover_text(format!("{size} 字节"));
                        cell(ui, columns[3], theme::mono(optional_hex(offset)));
                        cell(ui, columns[4], theme::mono(extra));
                        cell(ui, columns[5], theme::muted(kind)).on_hover_text(kind);
                    });
                }
            });
        if let Some(location) = select {
            self.select(location);
        }
        ui.label(theme::muted(
            "单击名称查看字节。地址、偏移与表内长度均为十六进制。",
        ));
    }
}
