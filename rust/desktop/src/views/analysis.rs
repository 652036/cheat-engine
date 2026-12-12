use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

use ce_core::{
    BinaryInfo, Error, InstructionRow, Snapshot, disassemble, inspect_binary, inspect_binary_file,
    parse_address,
};
use eframe::egui;

use crate::{FileTask, Studio, theme};

use super::{empty, feedback, hex_field};

mod structure;
use structure::{StructureAction, StructureEvent, StructureView};

const ROW_HEIGHT: f32 = 27.0;
const MAX_DECODE_BYTES: usize = 4096;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum AnalysisTab {
    #[default]
    Binary,
    Instructions,
    Structure,
}

#[derive(Default)]
pub(super) struct AnalysisView {
    tab: AnalysisTab,
    binary: BinaryView,
    instructions: InstructionsView,
    structure: StructureView,
}

#[derive(Default)]
struct BinaryView {
    job: Option<mpsc::Receiver<ce_core::Result<BinaryResult>>>,
    snapshot_source: bool,
    result: Option<BinaryResult>,
    error: Option<String>,
}

struct BinaryResult {
    source: String,
    info: BinaryInfo,
    from_snapshot: bool,
}

struct InstructionsView {
    address: String,
    bytes: usize,
    bitness: u32,
    decoded: Option<Decoded>,
    error: Option<String>,
}

struct Decoded {
    address: u64,
    bytes: Vec<u8>,
    bitness: u32,
    rows: Vec<InstructionRow>,
}

impl Default for InstructionsView {
    fn default() -> Self {
        Self {
            address: String::new(),
            bytes: 256,
            bitness: 64,
            decoded: None,
            error: None,
        }
    }
}

impl Studio {
    pub(crate) fn analysis_view(&mut self, ui: &mut egui::Ui) {
        let image = self.editor.as_ref().map(|editor| editor.image().clone());
        let state = &mut self.views.analysis;
        state.binary.poll(ui.ctx());
        let mut open_file = None;
        let mut jump = None;
        egui::ScrollArea::vertical()
            .id_salt("analysis_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut state.tab, AnalysisTab::Binary, "文件与节区");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Instructions, "x86 指令");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Structure, "结构视图");
                    });
                });
                ui.add_space(8.0);
                match state.tab {
                    AnalysisTab::Binary => {
                        if state.binary.view(ui, image.as_ref()) {
                            open_file = Some(FileTask::OpenAnalysis);
                        }
                    }
                    AnalysisTab::Instructions => jump = state.instructions.view(ui, image.as_ref()),
                    AnalysisTab::Structure => match state.structure.view(ui, image.as_ref()) {
                        Some(StructureAction::Jump(address)) => jump = Some(address),
                        Some(StructureAction::Import) => {
                            open_file = Some(FileTask::ImportStructure)
                        }
                        Some(StructureAction::Export) => {
                            open_file = Some(FileTask::ExportStructure)
                        }
                        None => {}
                    },
                }
            });
        if let Some(task) = open_file {
            self.open_file_dialog(task);
        }
        if let Some(address) = jump {
            self.open_memory_at(address);
        }
    }

    pub(crate) fn load_analysis_file(&mut self, path: PathBuf) {
        let binary = &mut self.views.analysis.binary;
        binary.start(false, move || {
            let source = path.display().to_string();
            let info = inspect_binary_file(&path)?;
            Ok(BinaryResult {
                source,
                info,
                from_snapshot: false,
            })
        });
    }

    pub(crate) fn load_structure_file(&mut self, path: PathBuf) {
        self.views.analysis.tab = AnalysisTab::Structure;
        self.views.analysis.structure.start_import(path);
    }

    pub(crate) fn save_structure_file(&mut self, path: PathBuf, overwrite: bool) {
        self.views.analysis.structure.start_save(path, overwrite);
    }

    pub(crate) fn has_unsaved_structure(&self) -> bool {
        self.views.analysis.structure.is_dirty()
    }

    pub(crate) fn structure_job_running(&self) -> bool {
        self.views.analysis.structure.reading_or_writing()
    }

    pub(crate) fn has_structure_modal(&self) -> bool {
        self.views.analysis.structure.import_dialog_open()
    }

    pub(crate) fn poll_structure_job(&mut self, ctx: &egui::Context) {
        let Some(event) = self.views.analysis.structure.poll(ctx) else {
            return;
        };
        match event {
            StructureEvent::Loaded(path, import) => {
                self.tab = crate::Tab::Analysis;
                self.views.analysis.tab = AnalysisTab::Structure;
                self.views.analysis.structure.imported(path, import);
            }
            StructureEvent::Saved(path, layout) => {
                self.views.analysis.structure.saved(path, &layout);
                self.notice("结构已导出为 CSX");
            }
            StructureEvent::Overwrite(path) => {
                self.confirm_overwrite(FileTask::ExportStructure, path)
            }
            StructureEvent::Failed(error) => {
                self.views.analysis.structure.failed(&error);
                self.error(error);
            }
        }
    }
}

impl AnalysisView {
    pub(super) fn target_changed(&mut self) {
        if self.binary.snapshot_source {
            self.binary.job = None;
            self.binary.error = None;
        }
        if self
            .binary
            .result
            .as_ref()
            .is_some_and(|result| result.from_snapshot)
        {
            self.binary.result = None;
        }
        self.instructions = InstructionsView::default();
        self.structure.target_changed();
    }
}

impl BinaryView {
    fn start(
        &mut self,
        snapshot_source: bool,
        run: impl FnOnce() -> ce_core::Result<BinaryResult> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.error = None;
        self.snapshot_source = snapshot_source;
        let (sender, receiver) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("ce-binary-analysis".into())
            .spawn(move || {
                let _ = sender.send(run());
            }) {
            Ok(_) => self.job = Some(receiver),
            Err(error) => self.error = Some(format!("无法启动后台分析：{error}")),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Invalid("后台分析意外停止".into())),
        };
        self.job = None;
        match result {
            Ok(result) => self.result = Some(result),
            Err(error) => self.error = Some(format!("无法分析文件：{error}")),
        }
    }

    fn view(&mut self, ui: &mut egui::Ui, image: Option<&Snapshot>) -> bool {
        let mut choose_file = false;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "二进制文件");
                ui.label(theme::muted("PE、ELF、Mach-O"));
                ui.separator();
                ui.add_enabled_ui(self.job.is_none(), |ui| {
                    choose_file = theme::primary(ui, "选择文件").clicked();
                    if let Some(image) = image
                        && theme::quiet(ui, "分析当前快照").clicked()
                    {
                        let image = image.clone();
                        self.start(true, move || {
                            inspect_binary(image.bytes()).map(|info| BinaryResult {
                                source: "快照副本".into(),
                                info,
                                from_snapshot: true,
                            })
                        });
                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    }
                });
                if self.job.is_some() {
                    ui.spinner();
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
            if self.result.is_none() && self.job.is_none() && self.error.is_none() {
                ui.label(theme::muted("查看对象文件的文件头、入口地址和节区范围。"));
            }
        });
        if let Some(result) = &self.result {
            ui.add_space(8.0);
            result.view(ui);
        }
        choose_file
    }
}

impl BinaryResult {
    fn view(&self, ui: &mut egui::Ui) {
        let info = &self.info;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(ui, "文件信息");
                ui.label(theme::muted(&self.source))
                    .on_hover_text(&self.source);
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                metadata(ui, "格式", &info.format);
                metadata(
                    ui,
                    "架构",
                    format!(
                        "{} · {} 位",
                        info.architecture,
                        if info.is_64 { 64 } else { 32 }
                    ),
                );
                metadata(
                    ui,
                    "字节序",
                    if info.little_endian {
                        "小端序"
                    } else {
                        "大端序"
                    },
                );
                metadata(ui, "类别", &info.kind);
                metadata(ui, "入口地址", format!("{:016X}", info.entry_point));
                metadata(ui, "映像基址", format!("{:016X}", info.image_base));
                metadata(ui, "文件大小", format!("{} 字节", info.file_size));
            });
        });
        ui.add_space(8.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(ui, "节区");
                ui.label(theme::muted(format!("{} 个节区", info.sections.len())));
            });
            if info.sections.is_empty() {
                return;
            }
            ui.separator();
            let name_width = (ui.available_width() - 610.0).max(105.0);
            let columns = [name_width, 143.0, 110.0, 118.0, 105.0, 92.0];
            labels(
                ui,
                &columns,
                [
                    "名称",
                    "虚拟地址",
                    "虚拟长度",
                    "文件偏移",
                    "文件长度",
                    "类别",
                ],
            );
            egui::ScrollArea::vertical()
                .id_salt("analysis_sections")
                .max_height(390.0)
                .auto_shrink([false, true])
                .show_rows(ui, ROW_HEIGHT, info.sections.len(), |ui, range| {
                    for index in range {
                        let section = &info.sections[index];
                        striped(ui, index, |ui| {
                            cell(ui, columns[0], theme::mono(&section.name))
                                .on_hover_text(&section.name);
                            cell(
                                ui,
                                columns[1],
                                theme::mono(format!("{:016X}", section.address)),
                            );
                            cell(ui, columns[2], theme::mono(format!("{:X}", section.size)));
                            cell(
                                ui,
                                columns[3],
                                theme::mono(optional_hex(section.file_offset)),
                            );
                            cell(ui, columns[4], theme::mono(optional_hex(section.file_size)));
                            cell(ui, columns[5], theme::muted(&section.kind))
                                .on_hover_text(&section.kind);
                        });
                    }
                });
            ui.label(theme::muted("地址、偏移和长度以十六进制显示。"));
        });
    }
}

impl InstructionsView {
    fn view(&mut self, ui: &mut egui::Ui, image: Option<&Snapshot>) -> Option<u64> {
        let Some(image) = image else {
            empty(
                ui,
                "尚未打开快照",
                "从快照的指定地址读取字节，并按 x86 指令解码。",
            );
            return None;
        };
        if self.address.is_empty() {
            self.address = format!("{:X}", image.base());
        }
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "x86 指令");
                ui.separator();
                ui.label("起始地址");
                let input = ui.add(hex_field(&mut self.address, "十六进制地址", 135.0));
                ui.label("读取字节数");
                ui.add(egui::DragValue::new(&mut self.bytes).range(1..=MAX_DECODE_BYTES));
                ui.selectable_value(&mut self.bitness, 32, "32 位");
                ui.selectable_value(&mut self.bitness, 64, "64 位");
                if theme::primary(ui, "解码指令").clicked()
                    || (input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    match decode(image, &self.address, self.bytes, self.bitness) {
                        Ok(decoded) => {
                            self.decoded = Some(decoded);
                            self.error = None;
                        }
                        Err(error) => self.error = Some(format!("解码失败：{error}")),
                    }
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
        });
        let mut jump = None;
        if let Some(decoded) = &self.decoded {
            let stale = image
                .read(decoded.address, decoded.bytes.len())
                .map_or(true, |bytes| bytes != decoded.bytes);
            ui.add_space(8.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    theme::section(ui, "解码结果");
                    ui.label(theme::muted(format!(
                        "{} 条指令 · {} 字节 · x86-{}",
                        decoded.rows.len(),
                        decoded.bytes.len(),
                        decoded.bitness
                    )));
                    if stale {
                        ui.label(egui::RichText::new("字节已变化，请重新解码").color(theme::AMBER));
                    }
                });
                ui.separator();
                let columns = [145.0, 320.0, (ui.available_width() - 491.0).max(120.0)];
                labels(ui, &columns, ["地址", "指令字节", "反汇编 · Intel"]);
                egui::ScrollArea::vertical()
                    .id_salt("analysis_instructions")
                    .max_height(420.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, ROW_HEIGHT, decoded.rows.len(), |ui, range| {
                        for index in range {
                            let row = &decoded.rows[index];
                            striped(ui, index, |ui| {
                                let address = ui.add_sized(
                                    [columns[0], ROW_HEIGHT],
                                    egui::Button::new(theme::mono(format!("{:016X}", row.address)))
                                        .frame(false),
                                );
                                if address.on_hover_text("转到内存").clicked() {
                                    jump = Some(row.address);
                                }
                                let bytes = row
                                    .bytes
                                    .iter()
                                    .map(|byte| format!("{byte:02X}"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                cell(ui, columns[1], theme::mono(bytes));
                                let text = if row.valid {
                                    theme::mono(&row.text)
                                } else {
                                    egui::RichText::new(&row.text).color(theme::AMBER)
                                };
                                cell(ui, columns[2], text).on_hover_text(&row.text);
                            });
                        }
                    });
            });
        }
        jump
    }
}

fn decode(image: &Snapshot, address: &str, bytes: usize, bitness: u32) -> ce_core::Result<Decoded> {
    let address = parse_address(address)?;
    let bytes = bytes.min(image.len() - image.offset(address)?);
    let rows = disassemble(image, address, bytes, bitness, MAX_DECODE_BYTES)?;
    Ok(Decoded {
        address,
        bytes: image.read(address, bytes)?.to_vec(),
        bitness,
        rows,
    })
}

fn metadata(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    ui.vertical(|ui| {
        ui.label(theme::muted(label));
        ui.label(theme::mono(value));
    });
    ui.add_space(14.0);
}

fn labels<const N: usize>(ui: &mut egui::Ui, widths: &[f32; N], labels: [&str; N]) {
    ui.horizontal(|ui| {
        for (&width, name) in widths.iter().zip(labels) {
            cell(ui, width, theme::muted(name));
        }
    });
}

fn cell(ui: &mut egui::Ui, width: f32, text: egui::RichText) -> egui::Response {
    ui.add_sized([width, ROW_HEIGHT], egui::Label::new(text).truncate())
}

fn striped(ui: &mut egui::Ui, index: usize, contents: impl FnOnce(&mut egui::Ui)) {
    let background = if index % 2 == 1 {
        theme::PAPER
    } else {
        egui::Color32::TRANSPARENT
    };
    egui::Frame::new()
        .fill(background)
        .show(ui, |ui| ui.horizontal(contents));
}

fn optional_hex(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value:X}"))
}

#[cfg(test)]
mod tests {
    use super::decode;
    use ce_core::Snapshot;

    #[test]
    fn instruction_window_clamps_at_the_last_snapshot_byte() {
        let image = Snapshot::new(u64::MAX - 1, vec![0x90, 0xC3]).unwrap();
        let decoded = decode(&image, "FFFFFFFFFFFFFFFF", 200, 64).unwrap();
        assert_eq!(decoded.bytes, [0xC3]);
        assert_eq!(decoded.rows[0].address, u64::MAX);
        assert_eq!(decoded.rows[0].text, "ret");
    }
}
