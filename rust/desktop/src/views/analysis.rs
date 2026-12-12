//! Analysis routes share one guarded source lifecycle and a bounded worker per action.
use super::{feedback, hex_field};
use crate::{FileTask, Studio, theme};
use eframe::egui;
use std::path::PathBuf;

mod binary;
mod instructions;
use binary::{BinaryAction, BinaryView};
use instructions::InstructionsView;
mod dump;
pub(super) mod jobs;
mod managed;
mod structure;
use structure::{StructureAction, StructureEvent, StructureView};

const ROW_HEIGHT: f32 = 22.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum AnalysisTab {
    #[default]
    Binary,
    Dump,
    Instructions,
    Structure,
    Managed,
}

#[derive(Default)]
pub(super) struct AnalysisView {
    tab: AnalysisTab,
    binary: BinaryView,
    dump: dump::DumpView,
    instructions: InstructionsView,
    structure: StructureView,
    managed: managed::ManagedView,
}

impl Studio {
    pub(crate) fn inspect_structure_at(&mut self, address: u64) {
        self.tab = crate::Tab::Analysis;
        self.views.analysis.tab = AnalysisTab::Structure;
        self.views.analysis.structure.set_base(address);
    }

    pub(crate) fn analysis_view(&mut self, ui: &mut egui::Ui) {
        let image = self.editor.as_ref().map(|editor| editor.image().clone());
        let state = &mut self.views.analysis;
        let mut open_file = None;
        let mut jump = None;
        let mut watch = None;
        let mut store = None;
        egui::ScrollArea::vertical()
            .id_salt("analysis_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut state.tab, AnalysisTab::Binary, "文件与节区");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Dump, "转储内存段");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Instructions, "x86 指令");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Structure, "结构视图");
                        ui.selectable_value(&mut state.tab, AnalysisTab::Managed, "托管类型");
                    });
                });
                ui.add_space(8.0);
                match state.tab {
                    AnalysisTab::Binary => match state.binary.view(ui, image.as_ref()) {
                        Some(BinaryAction::Open) => open_file = Some(FileTask::OpenAnalysis),
                        Some(BinaryAction::Jump(address)) => jump = Some(address),
                        None => {}
                    },
                    AnalysisTab::Dump => {
                        if state.dump.view(ui) {
                            open_file = Some(FileTask::OpenDump);
                        }
                    }
                    AnalysisTab::Instructions => jump = state.instructions.view(ui, image.as_ref()),
                    AnalysisTab::Managed => {
                        if state.managed.view(ui, image.as_ref()) {
                            open_file = Some(FileTask::OpenManaged);
                        }
                    }
                    AnalysisTab::Structure => {
                        match state
                            .structure
                            .view(ui, image.as_ref(), &self.table.structures)
                        {
                            Some(StructureAction::Jump(address)) => jump = Some(address),
                            Some(StructureAction::Watch(address, ty, name)) => {
                                watch = Some((address, ty, name))
                            }
                            Some(StructureAction::Store(layout)) => store = Some(layout),
                            Some(StructureAction::Import) => {
                                open_file = Some(FileTask::ImportStructure)
                            }
                            Some(StructureAction::Export) => {
                                open_file = Some(FileTask::ExportStructure)
                            }
                            None => {}
                        }
                    }
                }
            });
        if let Some((address, ty, name)) = watch {
            self.add_inspected_value(address, ty, name);
        }
        if let Some(layout) = store {
            match self.append_structure_layouts(layout) {
                Ok(()) => {
                    self.views.analysis.structure.stored();
                    self.notice("结构已追加至当前地址表，请保存地址表。");
                }
                Err(error) => self.error(error),
            }
        }
        if let Some(task) = open_file {
            self.open_file_dialog(task);
        }
        if let Some(address) = jump {
            self.open_memory_at(address);
        }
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
            || self.views.analysis.dump.running()
            || self.views.analysis.binary.running()
            || self.views.analysis.managed.running()
            || self.views.memory.io.running()
    }

    pub(crate) fn has_structure_modal(&self) -> bool {
        self.views.analysis.structure.import_dialog_open()
    }

    pub(crate) fn poll_structure_job(&mut self, ctx: &egui::Context) {
        self.poll_memory_io(ctx);
        self.poll_dump(ctx);
        self.poll_binary(ctx);
        self.poll_managed(ctx);
        let Some(event) = self.views.analysis.structure.poll(ctx) else {
            return;
        };
        match event {
            StructureEvent::Loaded(path, import) => {
                self.tab = crate::Tab::Analysis;
                self.views.analysis.tab = AnalysisTab::Structure;
                if !import.layouts.is_empty() {
                    self.remember_file(FileTask::ImportStructure, &path, 0);
                }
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
        self.binary.target_changed();
        self.managed.target_changed();
        self.instructions = InstructionsView::default();
        self.structure.target_changed();
    }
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
