mod search;
use super::{AnalysisTab, ROW_HEIGHT, cell, jobs::Job, labels, striped};
use crate::{FileTask, Studio, Tab, theme};
use ce_core::{DumpFile, Error, MAX_SNAPSHOT_LEN, Snapshot, parse_address};
use eframe::egui;
use search::DumpSearch;
use std::{path::PathBuf, sync::Arc};

#[derive(Default)]
pub(super) struct DumpView {
    source: Option<(PathBuf, Arc<DumpFile>)>,
    search: DumpSearch,
    job: Job<DumpEvent>,
    filter: String,
    rows: Vec<usize>,
    selected: usize,
    offset: String,
    length: String,
    error: Option<String>,
}

enum DumpEvent {
    Opened(PathBuf, DumpFile),
    Extracted(Snapshot, String),
    Matches(ce_core::DumpScan),
    OpenHit(Snapshot, String, u64),
}

impl Studio {
    pub(crate) fn dump_source_path(&self) -> Option<&std::path::Path> {
        self.views
            .analysis
            .dump
            .source
            .as_ref()
            .map(|(path, _)| path.as_path())
    }

    pub(crate) fn open_dump_file(&mut self, path: PathBuf) {
        self.tab = Tab::Analysis;
        let analysis = &mut self.views.analysis;
        analysis.tab = AnalysisTab::Dump;
        let result = analysis.dump.job.start("ce-open-dump", move || {
            let dump = DumpFile::open(&path)?;
            Ok(DumpEvent::Opened(path, dump))
        });
        analysis.dump.error = result.err().map(|error| error.to_string());
    }

    pub(super) fn poll_dump(&mut self, ctx: &egui::Context) {
        let view = &mut self.views.analysis.dump;
        let Some(event) = view.job.poll(ctx) else {
            return;
        };
        if view
            .search
            .progress
            .take()
            .is_some_and(|progress| progress.is_cancelled())
        {
            self.notice("转储查找已停止");
            return;
        }
        match event {
            Ok(DumpEvent::Opened(path, file)) => {
                view.set_source(path.clone(), file);
                self.remember_file(FileTask::OpenDump, &path, 0);
                self.notice("转储目录已载入，请选择一段作为快照");
            }
            Ok(DumpEvent::OpenHit(image, label, address)) => {
                self.request_snapshot_at(image, label, address)
            }
            Ok(DumpEvent::Matches(result)) => {
                let count = result.count;
                view.search.result = Some(result);
                self.notice(format!("转储查找完成，共 {count} 条命中"));
            }
            Ok(DumpEvent::Extracted(image, label)) => {
                self.request_snapshot(image, None, label);
            }
            Err(error) => {
                view.error = Some(error.to_string());
                self.error(error);
            }
        }
    }
}

impl DumpView {
    pub(super) fn running(&self) -> bool {
        self.job.running()
    }

    fn set_source(&mut self, path: PathBuf, file: DumpFile) {
        self.search = DumpSearch::default();
        self.filter.clear();
        self.rows = (0..file.regions().len()).collect();
        self.source = Some((path, Arc::new(file)));
        self.select(0);
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.error = None;
        self.offset = "0".to_owned();
        let region = self.source.as_ref().unwrap().1.regions()[index];
        self.length = region.len.min(MAX_SNAPSHOT_LEN as u64).to_string();
    }

    fn selected_range(&self, dump: &DumpFile) -> ce_core::Result<(u64, u64)> {
        let segment = dump.descriptor(self.selected)?;
        let offset = parse_address(&self.offset)?;
        let length: u64 = self
            .length
            .trim()
            .parse()
            .map_err(|_| Error::Invalid("长度请填写十进制字节数".to_owned()))?;
        if length == 0
            || length > MAX_SNAPSHOT_LEN as u64
            || offset >= segment.len
            || length > segment.len - offset
        {
            return Err(Error::Invalid(
                "范围须落在已捕获的段内，且不超过 512 MiB".into(),
            ));
        }
        Ok((offset, length))
    }

    pub(super) fn view(&mut self, ui: &mut egui::Ui) -> bool {
        let mut choose = false;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.running(), egui::Button::new("打开转储…"))
                    .clicked()
                {
                    choose = true;
                }
                if let Some((path, file)) = &self.source {
                    ui.add_enabled_ui(!self.running(), |ui| {
                        ui.selectable_value(&mut self.search.open, false, "段目录");
                        ui.selectable_value(&mut self.search.open, true, "跨段查找");
                    });
                    let title = path.file_name().unwrap_or_default().to_string_lossy();
                    ui.label(theme::preview(&title, 42).as_ref())
                        .on_hover_text(path.display().to_string());
                    ui.separator();
                    ui.label(theme::muted(format!(
                        "{} · {} 段",
                        file.kind().label(),
                        file.regions().len()
                    )));
                } else {
                    ui.label("Windows Minidump 和 ELF Core");
                }
                if self.running() {
                    ui.spinner();
                }
            });
            if let Some(error) = &self.error {
                super::feedback(ui, error);
            }
            let Some((path, file)) = &self.source else {
                ui.label(theme::muted(
                    "只读取文件目录与所选内存段。不会运行文件，也不读取段间空洞。",
                ));
                return;
            };
            let file = Arc::clone(file);
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            ui.separator();
            if self.search.open {
                self.search_panel(ui, file, &name);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("地址定位");
                if ui
                    .add(super::hex_field(
                        &mut self.filter,
                        "十六进制虚拟地址",
                        165.0,
                    ))
                    .changed()
                {
                    self.rows.clear();
                    let filter = self.filter.trim();
                    let requested = parse_address(filter).ok();
                    self.rows
                        .extend(file.regions().iter().enumerate().filter_map(|(i, region)| {
                            (filter.is_empty()
                                || requested.is_some_and(|addr| {
                                    addr >= region.base && addr - region.base < region.len
                                }))
                            .then_some(i)
                        }));
                    if let Some(&index) = self.rows.first() {
                        self.select(index);
                    }
                }
                ui.label(theme::muted(format!("显示 {} 段", self.rows.len())));
                ui.label(theme::muted("长度按十进制显示，仅提取已捕获字节。"));
            });
            let columns = [61.0, 144.0, 145.0, 118.0, 118.0, 135.0, 60.0];
            labels(
                ui,
                &columns,
                [
                    "编号",
                    "基址",
                    "末地址",
                    "捕获长度",
                    "映射长度",
                    "文件偏移",
                    "权限",
                ],
            );
            egui::ScrollArea::vertical()
                .id_salt("dump_rows")
                .max_height((ui.available_height() - 96.0).clamp(120.0, 380.0))
                .auto_shrink([false, true])
                .show_rows(ui, ROW_HEIGHT, self.rows.len(), |ui, rows| {
                    for row in rows {
                        let i = self.rows[row];
                        let region = file.regions()[i];
                        striped(ui, row, |ui| {
                            let response = ui.add_sized(
                                [columns[0], ROW_HEIGHT],
                                egui::Button::selectable(self.selected == i, i.to_string()),
                            );
                            let address = ui.add_sized(
                                [columns[1], ROW_HEIGHT],
                                egui::Button::selectable(
                                    self.selected == i,
                                    theme::mono(format!("{:016X}", region.base)),
                                ),
                            );
                            if response.clicked() || address.clicked() {
                                self.select(i);
                            }
                            for (&width, text) in columns[2..].iter().zip([
                                format!("{:016X}", region.base + (region.len - 1)),
                                region.len.to_string(),
                                region.mapped_len.to_string(),
                                format!("{:X}", region.file_offset),
                                region.protection(),
                            ]) {
                                cell(ui, width, theme::mono(&text)).on_hover_text(text);
                            }
                        });
                    }
                });
            if self.rows.is_empty() {
                ui.label(theme::muted("没有已捕获的段包含此地址。"));
                return;
            }
            ui.separator();
            let segment = file.regions()[self.selected];
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("段 #{}", self.selected));
                ui.label("段内偏移（十六进制）");
                ui.add(super::hex_field(&mut self.offset, "0", 118.0));
                ui.label("字节数");
                ui.add(
                    egui::TextEdit::singleline(&mut self.length)
                        .desired_width(104.0)
                        .char_limit(20),
                );
                let range = self.selected_range(&file);
                if ui
                    .add_enabled(
                        range.is_ok() && !self.running(),
                        egui::Button::new("载入为快照"),
                    )
                    .clicked()
                    && let Ok((offset, length)) = range.as_ref()
                {
                    let (offset, length, index, source) =
                        (*offset, *length, self.selected, Arc::clone(&file));
                    let label = format!("{name} · 段 #{index} + {offset:X}");
                    self.error = self
                        .job
                        .start("ce-read-dump", move || {
                            Ok(DumpEvent::Extracted(
                                source.range(index, offset, length)?,
                                label,
                            ))
                        })
                        .err()
                        .map(|error| error.to_string());
                }
                match range {
                    Ok((offset, _)) => {
                        ui.label(theme::mono(format!("基址 {:X}", segment.base + offset)));
                    }
                    Err(error) => super::feedback(ui, &error.to_string()),
                }
            });
            if segment.len > MAX_SNAPSHOT_LEN as u64 {
                ui.label(
                    egui::RichText::new("段超过 512 MiB，默认只载入前 512 MiB，可调整范围。")
                        .color(theme::AMBER),
                );
            }
        });
        choose
    }
}
