use std::{
    path::PathBuf,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use ce_core::{
    Address, AddressBase, Error, PointerOptions, PointerResults, Progress, Snapshot, ValueType,
    parse_address, recheck_pointers, scan_pointers,
};
use eframe::egui;

use crate::{FileTask, Studio, theme};

use super::{TypeInput, empty, feedback, hex_field, signed_hex};

pub(super) struct PointerView {
    target: String,
    options: PointerOptions,
    offset_input: String,
    alignment: usize,
    job: Option<PointerJob>,
    data: Option<PointerData>,
    comparison_target: String,
    comparison: Option<(PathBuf, Snapshot)>,
    checked: Option<(u64, Vec<Address>)>,
    selected: Option<usize>,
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
            data: None,
            comparison_target: String::new(),
            comparison: None,
            checked: None,
            selected: None,
            watch_type: TypeInput::default(),
            error: None,
            status: None,
        }
    }
}

struct PointerData {
    target: u64,
    width: usize,
    results: Arc<PointerResults>,
}

enum JobOutput {
    Scanned(PointerData),
    Loaded(PathBuf, Snapshot),
    Checked(u64, Vec<Address>),
}

struct PointerJob {
    title: &'static str,
    progress: Progress,
    receiver: mpsc::Receiver<ce_core::Result<JobOutput>>,
}

enum PointerAction {
    ChooseComparison,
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
        self.views.pointers.target_changed();
        self.views.pointers = PointerView::default();
        let state = &mut self.views.pointers;
        state.target = format!("{target:X}");
        state.comparison_target = format!("{comparison_target:X}");
        state.comparison = Some((PathBuf::from("教程：指针迁移快照"), comparison));
    }

    pub(crate) fn pointers_view(&mut self, ui: &mut egui::Ui) {
        let Some(image) = self.editor.as_ref().map(|editor| editor.image().clone()) else {
            empty(
                ui,
                "尚未打开快照",
                "指针扫描需要包含目标地址的快照，可打开包含内存字节的文件或载入教程。",
            );
            return;
        };
        let state = &mut self.views.pointers;
        state.poll(ui.ctx());
        if state.target.is_empty() {
            state.target = format!("{:X}", image.base());
        }
        let table_width = self.views.table.pointer_width;
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("pointers_view")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                state.controls(ui, &image);
                ui.add_space(8.0);
                if state.data.is_some() {
                    if state.comparison_controls(ui, &image) {
                        action = Some(PointerAction::ChooseComparison);
                    }
                    ui.add_space(8.0);
                    let result_action = state.results(ui, &image, table_width);
                    if result_action.is_some() {
                        action = result_action;
                    }
                }
            });
        match action {
            Some(PointerAction::ChooseComparison) => {
                self.open_file_dialog(FileTask::OpenPointerComparison)
            }
            Some(PointerAction::View(address)) => self.open_memory_at(address),
            Some(PointerAction::Add(address, ty)) => self.add_pointer_entry(address, ty),
            None => {}
        }
    }

    pub(crate) fn load_pointer_comparison_file(&mut self, path: PathBuf) {
        let Some(image) = self.editor.as_ref().map(|editor| editor.image()) else {
            return;
        };
        let state = &mut self.views.pointers;
        let base = image.base();
        state.start_job("载入复核文件", move |_| {
            Snapshot::load(&path, base).map(|snapshot| JobOutput::Loaded(path, snapshot))
        });
    }
}

impl PointerView {
    pub(super) fn target_changed(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        self.target.clear();
        self.data = None;
        self.comparison_target.clear();
        self.comparison = None;
        self.checked = None;
        self.selected = None;
        self.status = None;
        self.error = None;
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

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Invalid("后台任务意外停止".into())),
        };
        let cancelled = job.progress.is_cancelled();
        self.job = None;
        if cancelled {
            self.status = Some("任务已取消".into());
            return;
        }
        match result {
            Ok(JobOutput::Scanned(data)) => {
                if self.comparison.is_none() || self.comparison_target.is_empty() {
                    self.comparison_target = format!("{:X}", data.target);
                }
                self.selected = (!data.results.paths.is_empty()).then_some(0);
                self.status = Some(format!(
                    "扫描完成，找到 {} 条路径",
                    data.results.paths.len()
                ));
                self.data = Some(data);
                self.checked = None;
            }
            Ok(JobOutput::Loaded(path, image)) => {
                self.comparison = Some((path, image));
                self.checked = None;
                self.selected = None;
                self.status = Some("复核文件已载入".into());
            }
            Ok(JobOutput::Checked(target, paths)) => {
                self.selected = (!paths.is_empty()).then_some(0);
                self.status = Some(format!("复核完成，保留 {} 条路径", paths.len()));
                self.checked = Some((target, paths));
            }
            Err(Error::Cancelled) => self.status = Some("任务已取消".into()),
            Err(error) => self.error = Some(format!("任务失败：{error}")),
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, image: &Snapshot) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(ui, "指针扫描");
                ui.label(theme::muted("查找在快照中能够解析到目标地址的路径。"));
            });
            ui.add_space(2.0);
            let mut start = false;
            ui.add_enabled_ui(self.job.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("目标地址");
                    let input = ui.add(hex_field(&mut self.target, "十六进制地址", 144.0));
                    ui.separator();
                    ui.label("指针宽度");
                    ui.selectable_value(&mut self.options.pointer_width, 4, "32 位");
                    ui.selectable_value(&mut self.options.pointer_width, 8, "64 位");
                    ui.label("最大层数");
                    ui.add(egui::DragValue::new(&mut self.options.max_depth).range(1..=16));
                    ui.label("最大偏移");
                    ui.add(hex_field(&mut self.offset_input, "1000", 72.0));
                    start = theme::primary(ui, "扫描指针").clicked()
                        || (input.lost_focus()
                            && ui.is_enabled()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("地址对齐");
                    ui.add(egui::DragValue::new(&mut self.alignment).range(0..=4096));
                    ui.label(theme::muted("0 为指针宽度，1 为逐字节"));
                    ui.separator();
                    ui.label("结果上限");
                    ui.add(
                        egui::DragValue::new(&mut self.options.max_results)
                            .range(1..=100_000)
                            .speed(20),
                    );
                });
            });
            if start {
                let input = parse_address(&self.target).and_then(|target| {
                    image.offset(target)?;
                    let max_offset = parse_address(&self.offset_input)?;
                    Ok((target, max_offset))
                });
                match input {
                    Ok((target, max_offset)) => {
                        let image = image.clone();
                        let options = PointerOptions {
                            max_offset,
                            alignment: self.alignment as u64,
                            ..self.options.clone()
                        };
                        self.start_job("扫描指针", move |progress| {
                            let results = scan_pointers(&image, target, &options, progress)?;
                            Ok(JobOutput::Scanned(PointerData {
                                target,
                                width: options.pointer_width,
                                results: Arc::new(results),
                            }))
                        });
                        ui.ctx().request_repaint_after(Duration::from_millis(40));
                    }
                    Err(error) => self.error = Some(format!("扫描参数无效：{error}")),
                }
            }
            if let Some(job) = &self.job {
                ui.horizontal(|ui| {
                    ui.label(job.title);
                    if job.title == "载入复核文件" {
                        ui.spinner();
                    } else {
                        ui.add(
                            egui::ProgressBar::new(job.progress.fraction())
                                .desired_width(210.0)
                                .show_percentage(),
                        );
                    }
                    if ui
                        .add_enabled(!job.progress.is_cancelled(), egui::Button::new("取消"))
                        .clicked()
                    {
                        job.progress.cancel();
                    }
                });
            }
            if let Some(status) = &self.status {
                ui.label(theme::muted(status));
            }
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
        });
    }

    fn comparison_controls(&mut self, ui: &mut egui::Ui, current: &Snapshot) -> bool {
        let mut select = false;
        let Some((width, results)) = self
            .data
            .as_ref()
            .map(|data| (data.width, Arc::clone(&data.results)))
        else {
            return select;
        };
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "复核指针");
                if ui
                    .add_enabled(self.job.is_none(), egui::Button::new("选择复核快照"))
                    .clicked()
                {
                    select = true;
                }
                if let Some((path, _)) = &self.comparison {
                    ui.label(theme::muted(
                        path.file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy(),
                    ))
                    .on_hover_text(path.display().to_string());
                    if theme::quiet(ui, "使用当前快照").clicked() {
                        self.comparison = None;
                        self.checked = None;
                        self.selected = None;
                    }
                } else {
                    ui.label(theme::muted("当前快照"));
                }
                ui.label("复核地址");
                ui.add(hex_field(
                    &mut self.comparison_target,
                    "移动后的目标",
                    135.0,
                ));
                if ui
                    .add_enabled(
                        self.job.is_none() && !results.paths.is_empty(),
                        egui::Button::new("执行复核"),
                    )
                    .clicked()
                {
                    let image = self
                        .comparison
                        .as_ref()
                        .map(|(_, image)| image)
                        .unwrap_or(current)
                        .clone();
                    match parse_address(&self.comparison_target)
                        .and_then(|target| image.offset(target).map(|_| target))
                    {
                        Ok(target) => {
                            self.start_job("复核指针", move |progress| {
                                recheck_pointers(&image, target, &results.paths, width, progress)
                                    .map(|paths| JobOutput::Checked(target, paths))
                            });
                            ui.ctx().request_repaint_after(Duration::from_millis(40));
                        }
                        Err(error) => self.error = Some(format!("复核地址无效：{error}")),
                    }
                }
            });
        });
        select
    }

    fn results(
        &mut self,
        ui: &mut egui::Ui,
        image: &Snapshot,
        table_width: usize,
    ) -> Option<PointerAction> {
        let data = self.data.as_ref()?;
        let mut action = None;
        let mut restore = false;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (target, rows) = self
                .checked
                .as_ref()
                .map_or((data.target, &data.results.paths), |(target, rows)| {
                    (*target, rows)
                });
            ui.horizontal_wrapped(|ui| {
                theme::section(
                    ui,
                    if self.checked.is_some() {
                        "复核结果"
                    } else {
                        "扫描结果"
                    },
                );
                ui.label(theme::muted(format!(
                    "{} 条路径 · {} 位指针",
                    rows.len(),
                    data.width * 8
                )));
                ui.label(theme::mono(format!("目标 {target:016X}")));
                if self.checked.is_some() && theme::quiet(ui, "查看原扫描结果").clicked() {
                    restore = true;
                }
                if data.results.truncated {
                    ui.label(egui::RichText::new("原扫描达到结果或搜索上限").color(theme::AMBER));
                }
            });
            if rows.is_empty() {
                ui.add_space(8.0);
                ui.label(theme::muted("没有找到解析到目标的路径。"));
                return;
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("pointer_rows")
                .max_height(270.0)
                .auto_shrink([false, true])
                .show_rows(ui, 25.0, rows.len(), |ui, range| {
                    for index in range {
                        let address = &rows[index];
                        let offsets = address
                            .offsets
                            .iter()
                            .copied()
                            .map(signed_hex)
                            .collect::<Vec<_>>()
                            .join(" → ");
                        let text = format!("{}  →  {offsets}", address.base_expression());
                        let accepted = ui
                            .add_sized(
                                [ui.available_width(), 25.0],
                                egui::Button::selectable(
                                    self.selected == Some(index),
                                    theme::mono(&text),
                                )
                                .small()
                                .truncate(),
                            )
                            .on_hover_text(&text);
                        accepted.context_menu(|ui| {
                            if ui.button("复制完整路径").clicked() {
                                ui.ctx().copy_text(text.clone());
                                ui.close();
                            }
                        });
                        if accepted.clicked() {
                            self.selected = Some(index);
                        }
                        if accepted.double_clicked()
                            && let AddressBase::Absolute(root) = address.base
                            && image.offset(root).is_ok()
                        {
                            action = Some(PointerAction::View(root));
                        }
                    }
                });
            if let Some(address) = self.selected.and_then(|index| rows.get(index)) {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    self.watch_type.ui(ui, "pointer_watch_type", false);
                    let add = ui
                        .add_enabled(table_width == data.width, egui::Button::new("添加到地址表"));
                    if table_width != data.width {
                        add.on_disabled_hover_text("请先在地址表的解析设置中选择相同的指针位宽。");
                        ui.label(theme::muted("地址表指针位宽与此结果不同"));
                    } else if add.clicked() {
                        match self.watch_type.value_type() {
                            Ok(ty) => action = Some(PointerAction::Add(address.clone(), ty)),
                            Err(error) => self.error = Some(format!("数据类型无效：{error}")),
                        }
                    }
                    if let AddressBase::Absolute(root) = address.base
                        && image.offset(root).is_ok()
                        && theme::quiet(ui, "查看根地址").clicked()
                    {
                        action = Some(PointerAction::View(root));
                    }
                });
            }
        });
        if restore {
            self.checked = None;
            self.selected = (!data.results.paths.is_empty()).then_some(0);
        }
        action
    }
}
