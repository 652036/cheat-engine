use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use ce_core::{
    Address, AddressBase, Error, PointerConstraints, PointerOptions, PointerSet, Progress,
    Snapshot, ValueType, parse_address, parse_address_offset, scan_pointers_with,
};
use eframe::egui;

use crate::{FileTask, Studio, Tab, theme};

mod lifecycle;
mod options;
mod rows;
use lifecycle::Pending;
use options::FilterDraft;

use super::{TypeInput, empty, feedback, hex_field, signed_hex};

pub(super) struct PointerView {
    target: String,
    options: PointerOptions,
    offset_input: String,
    alignment: usize,
    job: Option<PointerJob>,
    pending: Option<Pending>,
    original_path: Option<PathBuf>,
    imported_paths: Vec<PathBuf>,
    checked_path: Option<PathBuf>,
    comparison_file: bool,
    original_dirty: bool,
    dirty: bool,
    data: Option<Arc<PointerSet>>,
    filters: FilterDraft,
    comparison_base: String,
    rebase: bool,
    comparison_target: String,
    comparison: Option<(PathBuf, Snapshot)>,
    checked: Option<Arc<PointerSet>>,
    selected: Option<usize>,
    last_click: Option<(usize, f64)>,
    watch_type: TypeInput,
    error: Option<String>,
    status: Option<String>,
}

impl Default for PointerView {
    fn default() -> Self {
        let options = PointerOptions::default();
        Self {
            target: String::new(),
            offset_input: format!("{:X}", options.max_offset),
            alignment: options.alignment as usize,
            options,
            job: None,
            pending: None,
            original_path: None,
            imported_paths: Vec::new(),
            checked_path: None,
            comparison_file: false,
            original_dirty: false,
            dirty: false,
            data: None,
            filters: FilterDraft::default(),
            comparison_base: String::new(),
            rebase: false,
            comparison_target: String::new(),
            comparison: None,
            checked: None,
            selected: None,
            last_click: None,
            watch_type: TypeInput::default(),
            error: None,
            status: None,
        }
    }
}

enum JobOutput {
    Scanned(PointerSet),
    Imported(PathBuf, PointerSet),
    Loaded(PathBuf, Snapshot),
    Checked(PointerSet),
}

struct PointerJob {
    title: &'static str,
    progress: Progress,
    receiver: mpsc::Receiver<ce_core::Result<JobOutput>>,
}

enum PointerAction {
    ChooseComparison,
    File(FileTask),
    View(u64),
    Add(Address, ValueType),
}

impl Studio {
    pub(crate) fn prepare_tutorial_pointers(
        &mut self,
        target: u64,
        comparison: Snapshot,
        comparison_target: u64,
    ) {
        self.views.pointers.replace_with(Pending::Tutorial {
            target,
            comparison,
            comparison_target,
        });
    }

    pub(crate) fn pointers_view(&mut self, ui: &mut egui::Ui) {
        let image = self.snapshot().cloned();
        let blocked = self.file_job.is_some() || self.has_pointer_modal();
        let state = &mut self.views.pointers;
        if let Some(path) = state.poll(ui.ctx()) {
            self.remember_file(FileTask::OpenPointers, &path, 0);
        }
        let state = &mut self.views.pointers;
        if let Some(image) = &image
            && state.target.is_empty()
        {
            state.target = format!("{:X}", image.base());
        }
        let table_width = self.views.table.pointer_width;
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("pointers_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if blocked {
                    ui.disable();
                }
                if let Some(image) = &image {
                    state.controls(ui, image, &mut action);
                } else {
                    if ui.button("打开指针结果…").clicked() {
                        action = Some(PointerAction::File(FileTask::OpenPointers));
                    }
                    if let Some(status) = &state.status {
                        ui.label(theme::muted(status));
                    }
                    if let Some(error) = &state.error {
                        feedback(ui, error);
                    }
                    if state.data.is_none() {
                        empty(
                            ui,
                            "尚未打开快照",
                            "可先打开 .ceptr 指针结果浏览，或载入快照后扫描。",
                        );
                    }
                }
                if state.data.is_some() {
                    ui.add_space(4.);
                    state.comparison_controls(ui, image.as_ref(), &mut action);
                    ui.add_space(4.);
                    if let Some(next) = state.results(ui, image.as_ref(), table_width) {
                        action = Some(next);
                    }
                }
            });
        self.views.pointers.confirmation(ui.ctx());
        match action {
            Some(PointerAction::File(task)) => self.open_file_dialog(task),
            Some(PointerAction::ChooseComparison) => {
                self.open_file_dialog(FileTask::OpenPointerComparison)
            }
            Some(PointerAction::View(address)) => self.open_memory_at(address),
            Some(PointerAction::Add(address, ty)) => self.add_pointer_entry(address, ty),
            None => {}
        }
    }

    pub(crate) fn load_pointer_comparison_file(&mut self, path: PathBuf) {
        let state = &mut self.views.pointers;
        let Some(data) = &state.data else {
            self.error("请先扫描指针或打开指针结果");
            return;
        };
        let base = if state.comparison_base.trim().is_empty() {
            data.source_base
        } else {
            match parse_address(&state.comparison_base) {
                Ok(base) => base,
                Err(err) => {
                    self.error(err);
                    return;
                }
            }
        };
        state.start_job("载入复核文件", move |_| {
            Snapshot::load(&path, base).map(|snapshot| JobOutput::Loaded(path, snapshot))
        });
    }

    pub(crate) fn open_pointer_results(&mut self, path: PathBuf) {
        self.tab = Tab::Pointers;
        self.views.pointers.replace_with(Pending::Open(path));
    }

    pub(crate) fn save_pointer_results(&mut self, path: PathBuf, overwrite: bool) {
        let state = &self.views.pointers;
        if state.job.is_some() {
            self.error("请先等待当前任务完成。");
            return;
        }
        let Some(set) = state.checked.as_ref().or(state.data.as_ref()).cloned() else {
            self.error("当前没有指针结果可保存");
            return;
        };
        self.save_worker(FileTask::SavePointers, path, overwrite, move |path| {
            set.save(path, overwrite)
        });
    }
}

impl PointerView {
    pub(super) fn target_changed(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        *self = Self::default();
    }

    fn start_job(
        &mut self,
        title: &'static str,
        run: impl FnOnce(&Progress) -> ce_core::Result<JobOutput> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        let progress = Progress::default();
        let worker_progress = progress.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.error = None;
        self.status = None;
        match thread::Builder::new()
            .name("ce-pointer-work".into())
            .spawn(move || {
                let _ = sender.send(run(&worker_progress));
            }) {
            Ok(_) => {
                self.job = Some(PointerJob {
                    title,
                    progress,
                    receiver,
                })
            }
            Err(error) => self.error = Some(format!("无法启动后台任务：{error}")),
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<PathBuf> {
        let job = self.job.as_ref()?;
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
                return None;
            }
            Err(_) => Err(Error::Invalid("后台指针任务提前结束".into())),
        };
        let cancelled = job.progress.is_cancelled();
        self.job = None;
        if cancelled {
            self.status = Some("任务已取消".into());
            return None;
        }
        match result {
            Ok(JobOutput::Scanned(data)) => self.install(data, false),
            Ok(JobOutput::Imported(path, data)) => {
                self.comparison = None;
                self.install(data, true);
                self.original_path = Some(path.clone());
                return Some(path);
            }
            Ok(JobOutput::Loaded(path, image)) => {
                self.comparison_base = format!("{:X}", image.base());
                self.comparison = Some((path, image));
                self.comparison_file = true;
                self.status = Some("复核快照已载入，请核对目标地址后执行复核".into());
            }
            Ok(JobOutput::Checked(set)) => {
                self.last_click = None;
                self.selected = (!set.results.paths.is_empty()).then_some(0);
                self.status = Some(format!("复核完成，保留 {} 条路径", set.results.paths.len()));
                self.checked = Some(Arc::new(set));
                self.checked_path = None;
                self.dirty = true;
            }
            Err(Error::Cancelled) => self.status = Some("任务已取消".into()),
            Err(error) => self.error = Some(format!("任务失败：{error}")),
        }
        None
    }

    fn install(&mut self, data: PointerSet, imported: bool) {
        if self.comparison.is_none() || self.comparison_target.is_empty() {
            self.comparison_target = format!("{:X}", data.target);
        }
        self.target = format!("{:X}", data.target);
        self.options.pointer_width = data.pointer_width;
        self.comparison_base = format!(
            "{:X}",
            self.comparison
                .as_ref()
                .map_or(data.source_base, |(_, image)| image.base())
        );
        self.last_click = None;
        self.selected = (!data.results.paths.is_empty()).then_some(0);
        let title = if imported {
            "已打开指针结果"
        } else {
            "扫描完成"
        };
        self.status = Some(format!("{title}，找到 {} 条路径", data.results.paths.len()));
        self.dirty = !imported;
        self.original_dirty = self.dirty;
        self.data = Some(Arc::new(data));
        self.original_path = None;
        self.imported_paths.clear();
        self.checked_path = None;
        self.checked = None;
        self.rebase = false;
    }
}
