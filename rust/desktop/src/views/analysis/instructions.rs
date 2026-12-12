//! Bounded linear x86 decoding. A previous window always starts at a known
//! earlier cursor, never at a guessed instruction boundary.

use super::super::{empty, feedback, hex_field};
use super::{AnalysisTab, ROW_HEIGHT, labels, striped};
use crate::{Studio, theme};
use ce_core::{InstructionRow, Snapshot, disassemble, parse_address};
use eframe::egui;
use std::{collections::VecDeque, fmt::Write as _};

const MAX_DECODE_BYTES: usize = 4096;

pub(super) struct InstructionsView {
    address: String,
    bytes: usize,
    bitness: u32,
    decoded: Option<Decoded>,
    history: VecDeque<u64>,
    filter: String,
    error: Option<String>,
}

struct Decoded {
    address: u64,
    bytes: Vec<u8>,
    bitness: u32,
    rows: Vec<InstructionRow>,
    visible: Vec<usize>,
}

impl Default for InstructionsView {
    fn default() -> Self {
        Self {
            address: String::new(),
            bytes: 256,
            bitness: 64,
            decoded: None,
            history: VecDeque::new(),
            filter: String::new(),
            error: None,
        }
    }
}

impl Studio {
    pub(crate) fn inspect_instructions_at(&mut self, address: u64, len: Option<usize>) {
        let Some(image) = self.snapshot().cloned() else {
            return;
        };
        self.tab = crate::Tab::Analysis;
        self.views.analysis.tab = AnalysisTab::Instructions;
        let state = &mut self.views.analysis.instructions;
        state.address = format!("{address:X}");
        state.bytes = len.unwrap_or(256).clamp(1, MAX_DECODE_BYTES);
        state.filter.clear();
        state.history.clear();
        state.refresh(&image);
    }
}

impl InstructionsView {
    fn refresh(&mut self, image: &Snapshot) {
        match decode(image, &self.address, self.bytes, self.bitness) {
            Ok(mut decoded) => {
                decoded.refilter(&self.filter);
                self.decoded = Some(decoded);
                self.error = None;
            }
            Err(error) => {
                self.decoded = None;
                self.error = Some(format!("解码失败：{error}"));
            }
        }
    }

    fn step(&mut self, image: &Snapshot, backwards: bool) {
        let Some(decoded) = &self.decoded else { return };
        let next = if backwards {
            self.history.pop_back()
        } else {
            let Some(next) = decoded.next(image) else {
                return;
            };
            if self.history.len() == 128 {
                self.history.pop_front();
            }
            self.history.push_back(decoded.address);
            Some(next)
        };
        if let Some(address) = next {
            self.address = format!("{address:X}");
            self.refresh(image);
        }
    }

    pub(super) fn view(&mut self, ui: &mut egui::Ui, image: Option<&Snapshot>) -> Option<u64> {
        let Some(image) = image else {
            empty(
                ui,
                "尚未打开快照",
                "从快照的指定地址读取字节，并按 x86 指令解码。",
            );
            return None;
        };
        if self.address.is_empty() && self.decoded.is_none() {
            self.address = format!("{:X}", image.base());
        }
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label("起始地址");
                let input = ui.add(hex_field(&mut self.address, "十六进制地址", 146.0));
                ui.label("字节数");
                ui.add(egui::DragValue::new(&mut self.bytes).range(1..=MAX_DECODE_BYTES));
                ui.selectable_value(&mut self.bitness, 32, "32 位");
                ui.selectable_value(&mut self.bitness, 64, "64 位");
                if theme::primary(ui, "解码指令").clicked()
                    || input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    self.history.clear();
                    self.refresh(image);
                }
                let ready = self.decoded.as_ref().is_some_and(|decoded| {
                    !decoded.stale(image)
                        && parse_address(&self.address).ok() == Some(decoded.address)
                        && self.bitness == decoded.bitness
                });
                if ui
                    .add_enabled(
                        ready && !self.history.is_empty(),
                        egui::Button::new("上一段"),
                    )
                    .clicked()
                {
                    self.step(image, true);
                }
                if ui
                    .add_enabled(
                        ready
                            && self
                                .decoded
                                .as_ref()
                                .is_some_and(|d| d.next(image).is_some()),
                        egui::Button::new("下一段"),
                    )
                    .clicked()
                {
                    self.step(image, false);
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
            if self.decoded.is_none() {
                ui.label(theme::muted(
                    "仅在当前快照内线性解码，请从已知指令边界开始。不会执行这些字节。",
                ));
            }
        });
        let mut jump = None;
        if let Some(decoded) = &mut self.decoded {
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut self.filter)
                                .desired_width(176.0)
                                .char_limit(128)
                                .hint_text("筛选指令文本"),
                        )
                        .changed()
                    {
                        decoded.refilter(&self.filter);
                    }
                    ui.label(theme::muted(format!(
                        "{} / {} 条指令 · {} 字节 · x86-{}",
                        decoded.visible.len(),
                        decoded.rows.len(),
                        decoded.bytes.len(),
                        decoded.bitness
                    )));
                    if ui
                        .add_enabled(!decoded.visible.is_empty(), egui::Button::new("复制列表"))
                        .clicked()
                    {
                        ui.ctx().copy_text(decoded.export());
                    }
                    if decoded.stale(image) {
                        ui.label(egui::RichText::new("字节已变化，请重新解码").color(theme::AMBER));
                    }
                });
                ui.separator();
                jump = decoded.table(ui);
            });
        }
        jump
    }
}

impl Decoded {
    fn stale(&self, image: &Snapshot) -> bool {
        image
            .read(self.address, self.bytes.len())
            .map_or(true, |bytes| bytes != self.bytes)
    }

    fn next(&self, image: &Snapshot) -> Option<u64> {
        let end = self.address.checked_add(self.bytes.len() as u64)?;
        if end > image.last() {
            return None;
        }
        // Retry an incomplete final instruction with bytes from the next window.
        if let Some(last) = self.rows.last()
            && !last.valid
            && last.address > self.address
        {
            return Some(last.address);
        }
        Some(end)
    }

    fn refilter(&mut self, filter: &str) {
        let query = filter.trim().to_ascii_lowercase();
        self.visible.clear();
        self.visible.extend(
            self.rows
                .iter()
                .enumerate()
                .filter(|(_, row)| {
                    query.is_empty() || row.text.to_ascii_lowercase().contains(&query)
                })
                .map(|(index, _)| index),
        );
    }

    fn export(&self) -> String {
        let mut text = String::new();
        for &i in &self.visible {
            let row = &self.rows[i];
            let _ = writeln!(
                text,
                "{:016X}\t{}\t{}",
                row.address,
                hex_bytes(row),
                row.text
            );
        }
        text
    }

    fn table(&self, ui: &mut egui::Ui) -> Option<u64> {
        if self.visible.is_empty() {
            ui.label(theme::muted("没有符合筛选条件的指令。"));
            return None;
        }
        let mut jump = None;
        let columns = [145.0, 341.0, (ui.available_width() - 521.0).max(120.0)];
        labels(ui, &columns, ["地址", "指令字节", "反汇编 · Intel"]);
        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 18.0).clamp(140.0, 1000.0);
        egui::ScrollArea::vertical()
            .id_salt(("analysis_instructions", self.address, self.bitness))
            .max_height(height)
            .auto_shrink([false, true])
            .show_rows(ui, ROW_HEIGHT, self.visible.len(), |ui, range| {
                for index in range {
                    let row = &self.rows[self.visible[index]];
                    striped(ui, index, |ui| {
                        let address = format!("{:016X}", row.address);
                        let button = ui.add_sized(
                            [columns[0], ROW_HEIGHT],
                            egui::Button::new(theme::mono(&address)).frame(false),
                        );
                        if button.on_hover_text("转到内存").clicked() {
                            jump = Some(row.address);
                        }
                        let bytes = hex_bytes(row);
                        let text = theme::mono(&row.text).color(if row.valid {
                            theme::INK
                        } else {
                            theme::AMBER
                        });
                        for (width, label, full) in [
                            (columns[1], theme::mono(&bytes), &bytes),
                            (columns[2], text, &row.text),
                        ] {
                            let response = ui
                                .add_sized(
                                    [width, ROW_HEIGHT],
                                    egui::Label::new(label)
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(full);
                            response.context_menu(|ui| {
                                for (name, value) in [
                                    ("复制地址", &address),
                                    ("复制字节", &bytes),
                                    ("复制指令", &row.text),
                                ] {
                                    if ui.button(name).clicked() {
                                        ui.ctx().copy_text(value.clone());
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });
                }
            });
        jump
    }
}

fn hex_bytes(row: &InstructionRow) -> String {
    row.bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode(image: &Snapshot, address: &str, bytes: usize, bitness: u32) -> ce_core::Result<Decoded> {
    let address = parse_address(address)?;
    let bytes = bytes
        .min(MAX_DECODE_BYTES)
        .min(image.len() - image.offset(address)?);
    let rows = disassemble(image, address, bytes, bitness, MAX_DECODE_BYTES)?;
    Ok(Decoded {
        address,
        bytes: image.read(address, bytes)?.to_vec(),
        bitness,
        visible: (0..rows.len()).collect(),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_window_clamps_at_the_last_snapshot_byte() {
        let image = Snapshot::new(u64::MAX - 1, vec![0x90, 0xC3]).unwrap();
        let decoded = decode(&image, "FFFFFFFFFFFFFFFF", 200, 64).unwrap();
        assert_eq!(decoded.bytes, [0xC3]);
        assert_eq!(decoded.rows[0].address, u64::MAX);
        assert_eq!(decoded.rows[0].text, "ret");
        assert!(decoded.next(&image).is_none());
    }

    #[test]
    fn instruction_windows_retry_partial_tails_and_restore_known_boundaries() {
        let image = Snapshot::new(0x2000, vec![0x90, 0x48, 0x89, 0xD8, 0xC3]).unwrap();
        let mut view = InstructionsView {
            address: "2000".into(),
            bytes: 3,
            ..Default::default()
        };
        view.refresh(&image);
        assert_eq!(view.decoded.as_ref().unwrap().next(&image), Some(0x2001));
        view.step(&image, false);
        let decoded = view.decoded.as_mut().unwrap();
        decoded.refilter("MOV");
        assert!(decoded.export().contains("mov rax,rbx"));
        assert_eq!(decoded.address, 0x2001);
        view.step(&image, true);
        assert_eq!(view.decoded.unwrap().address, 0x2000);
    }
}
