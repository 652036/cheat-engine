//! Keep the exact input bytes backing displayed file offsets. Subsequent edits
//! invalidate jumps but never reinterpret old metadata against a newer file.

mod navigation;
mod rows;

use super::{AnalysisTab, feedback, jobs::Job};
use crate::{FileTask, Studio, Tab, theme};
use ce_core::{BinaryInfo, BinarySymbols, Snapshot, inspect_binary, inspect_symbols};
use eframe::egui;
use navigation::Location;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct BinaryView {
    job: Job<BinaryEvent>,
    snapshot_job: bool,
    discard_result: bool,
    result: Option<BinaryResult>,
    error: Option<String>,
}

struct BinaryResult {
    source: Snapshot,
    path: Option<PathBuf>,
    info: BinaryInfo,
    symbols: BinarySymbols,
    symbol_error: Option<String>,
    filter: String,
    show_symbols: bool,
    rows: Vec<usize>,
    current: Option<Location>,
    location_input: String,
    use_offset: bool,
    location_error: Option<String>,
}

pub(super) enum BinaryAction {
    Open,
    Jump(u64),
}

enum BinaryEvent {
    Loaded(Box<BinaryResult>),
    Extracted(Snapshot, String),
}

impl Studio {
    pub(crate) fn binary_source_path(&self) -> Option<&std::path::Path> {
        self.views.analysis.binary.result.as_ref()?.path.as_deref()
    }

    pub(crate) fn load_analysis_file(&mut self, path: PathBuf) {
        self.tab = Tab::Analysis;
        self.views.analysis.tab = AnalysisTab::Binary;
        self.views.analysis.binary.start(false, move || {
            let source = Snapshot::load(&path, 0)?;
            BinaryResult::load(source, Some(path))
        });
    }

    pub(super) fn poll_binary(&mut self, ctx: &egui::Context) {
        let binary = &mut self.views.analysis.binary;
        let Some(event) = binary.job.poll(ctx) else {
            return;
        };
        if binary.discard_result {
            return;
        }
        match event {
            Ok(BinaryEvent::Loaded(result)) => {
                let path = result.path.clone();
                binary.result = Some(*result);
                if let Some(path) = path {
                    self.remember_file(FileTask::OpenAnalysis, &path, 0);
                }
            }
            Ok(BinaryEvent::Extracted(image, label)) => self.request_snapshot(image, None, label),
            Err(error) => {
                binary.error = Some(error.to_string());
                self.error(error);
            }
        }
    }
}

impl BinaryView {
    fn start(
        &mut self,
        snapshot_job: bool,
        run: impl FnOnce() -> ce_core::Result<BinaryEvent> + Send + 'static,
    ) {
        match self.job.start("ce-binary-inspection", run) {
            Ok(()) => {
                self.snapshot_job = snapshot_job;
                self.discard_result = false;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn target_changed(&mut self) {
        // Keep the worker slot until the outstanding read is actually done.
        if self.running() && self.snapshot_job {
            self.discard_result = true;
        }
        if self
            .result
            .as_ref()
            .is_some_and(|result| result.path.is_none())
        {
            self.result = None;
        }
    }

    pub(super) fn running(&self) -> bool {
        self.job.running()
    }

    pub(super) fn view(
        &mut self,
        ui: &mut egui::Ui,
        image: Option<&Snapshot>,
    ) -> Option<BinaryAction> {
        let mut action = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.running(), egui::Button::new("选择文件…"))
                    .clicked()
                {
                    action = Some(BinaryAction::Open);
                }
                if let Some(image) = image
                    && ui
                        .add_enabled(!self.running(), egui::Button::new("分析当前快照"))
                        .clicked()
                {
                    let snapshot = image.clone();
                    self.start(true, move || BinaryResult::load(snapshot, None));
                }
                if self.running() {
                    ui.spinner();
                }
                if let Some(result) = &self.result {
                    if ui
                        .add_enabled(!self.running(), egui::Button::new("关闭分析"))
                        .clicked()
                    {
                        self.result = None;
                        self.error = None;
                    } else if let Some(path) = &result.path {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(theme::preview(&name, 40).as_ref())
                            .on_hover_text(path.display().to_string());
                    } else if result.same_source(image) {
                        ui.label("当前快照");
                    } else {
                        ui.label(egui::RichText::new("快照已更新，请重新分析").color(theme::AMBER));
                    }
                } else if !self.running() {
                    ui.label(theme::muted(
                        "读取 PE、ELF、Mach-O 文件头、节区和内置符号。",
                    ));
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
        });
        let running = self.running();
        let Some(result) = self.result.as_mut() else {
            return action;
        };
        let mut extract = None;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            result.summary(ui);
            ui.separator();
            let same = result.same_source(image);
            ui.add_enabled_ui(!running && (result.path.is_some() || same), |ui| {
                let (section, jump) = result.navigation(ui, same);
                extract = section;
                if let Some(offset) = jump
                    && let Some(image) = image
                {
                    action = Some(BinaryAction::Jump(image.base() + offset));
                }
            });
            ui.separator();
            result.table(ui);
        });
        if let Some(index) = extract {
            let section = result.info.sections[index].clone();
            let source = result.source.clone();
            let from_snapshot = result.path.is_none();
            self.start(from_snapshot, move || {
                let image = section.snapshot(source.bytes())?;
                let label = format!(
                    "节区 {} · {:X}",
                    theme::preview(&section.name, 48),
                    image.base()
                );
                Ok(BinaryEvent::Extracted(image, label))
            });
        }
        action
    }
}

impl BinaryResult {
    fn load(source: Snapshot, path: Option<PathBuf>) -> ce_core::Result<BinaryEvent> {
        let info = inspect_binary(source.bytes())?;
        let (symbols, symbol_error) = match inspect_symbols(source.bytes()) {
            Ok(symbols) => (symbols, None),
            Err(error) => (BinarySymbols::default(), Some(error.to_string())),
        };
        let current = (info.entry_point != 0)
            .then(|| Location::at_address(&info, info.entry_point).ok())
            .flatten()
            .or_else(|| {
                info.sections
                    .iter()
                    .enumerate()
                    .find_map(|(i, section)| Location::from_section(section, i))
            });
        let rows = (0..info.sections.len()).collect();
        let location_input = current
            .map(|value| format!("{:X}", value.address))
            .unwrap_or_default();
        Ok(BinaryEvent::Loaded(Box::new(Self {
            source,
            path,
            info,
            symbols,
            symbol_error,
            rows,
            current,
            location_input,
            location_error: None,
            use_offset: false,
            show_symbols: false,
            filter: String::new(),
        })))
    }

    fn same_source(&self, image: Option<&Snapshot>) -> bool {
        self.path.is_none()
            && image.is_some_and(|image| {
                image.base() == self.source.base()
                    && std::ptr::eq(image.bytes(), self.source.bytes())
            })
    }

    fn summary(&self, ui: &mut egui::Ui) {
        let info = &self.info;
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, &format!("{} · {}", info.format, info.architecture));
            ui.label(format!(
                "{} 位 · {} · {} · {} 字节",
                if info.is_64 { 64 } else { 32 },
                if info.little_endian {
                    "小端"
                } else {
                    "大端"
                },
                info.kind,
                info.file_size
            ));
            ui.separator();
            ui.label(theme::muted("映像基址"));
            ui.label(theme::mono(format!("{:X}", info.image_base)));
            ui.label(theme::muted("入口"));
            ui.label(theme::mono(if info.entry_point == 0 {
                "—".into()
            } else {
                format!("{:X}", info.entry_point)
            }));
        });
    }
}
