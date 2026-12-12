//! Read-only managed declarations. Selected files are independent of the
//! scanner. A report for an edited snapshot must never be silently reused.
use super::{AnalysisTab, ROW_HEIGHT, cell, feedback, jobs::Job, striped};
use crate::{FileTask, Studio, Tab, theme};
use ce_core::{ManagedFile, Snapshot, inspect_managed};
use eframe::egui;
use std::path::PathBuf;

#[cfg(test)]
#[path = "../../../../core/tests/managed/fixtures.rs"]
mod fixtures;
#[cfg(test)]
mod tests;

enum Source {
    File(PathBuf),
    Image(Snapshot),
}

impl Source {
    fn current(&self, image: Option<&Snapshot>) -> bool {
        match self {
            Self::File(_) => true,
            Self::Image(original) => image.is_some_and(|now| {
                now.base() == original.base() && std::ptr::eq(original.bytes(), now.bytes())
            }),
        }
    }
}

#[derive(Default)]
pub(super) struct ManagedView {
    job: Job<ManagedFile>,
    pending: Option<Source>,
    source: Option<Source>,
    report: Option<Report>,
    error: Option<String>,
}

struct Report {
    file: ManagedFile,
    count: usize,
    filter: String,
    member: String,
    rows: Vec<usize>,
    selected: Option<usize>,
    shown: Vec<(bool, usize)>,
    reset_types: bool,
    reset_members: bool,
}

impl Studio {
    pub(crate) fn managed_source_path(&self) -> Option<&std::path::Path> {
        match &self.views.analysis.managed.source {
            Some(Source::File(path)) => Some(path),
            _ => None,
        }
    }

    pub(crate) fn load_managed_file(&mut self, path: PathBuf) {
        self.tab = Tab::Analysis;
        self.views.analysis.tab = AnalysisTab::Managed;
        self.views.analysis.managed.start(Source::File(path));
    }

    pub(super) fn poll_managed(&mut self, ctx: &egui::Context) {
        let image = self.editor.as_ref().map(|editor| editor.image());
        let managed = &mut self.views.analysis.managed;
        managed.verify_source(image);
        let Some(event) = managed.job.poll(ctx) else {
            return;
        };
        let Some(source) = managed.pending.take() else {
            return;
        };
        match event {
            Ok(file) => {
                managed.report = Some(Report::new(file));
                managed.source = Some(source);
                managed.error = None;
                if let Some(path) = self.managed_source_path().map(std::path::Path::to_owned) {
                    self.remember_file(FileTask::OpenManaged, &path, 0);
                }
                self.notice("已读取托管类型声明");
            }
            Err(error) => {
                managed.error = Some(if managed.report.is_some() {
                    format!("{error}。仍显示上一次成功读取的结果。")
                } else {
                    error.to_string()
                });
                self.error(error);
            }
        }
    }
}

impl ManagedView {
    pub(super) fn running(&self) -> bool {
        self.job.running()
    }

    pub(super) fn target_changed(&mut self) {
        self.verify_source(None);
    }

    fn verify_source(&mut self, image: Option<&Snapshot>) {
        if self.pending.as_ref().is_some_and(|s| !s.current(image)) {
            self.pending = None;
            self.error = Some("读取期间快照已变化，已放弃本次结果。".into());
        }
        if self.source.as_ref().is_some_and(|s| !s.current(image)) {
            self.report = None;
            self.source = None;
            self.error = Some("快照已变化，请重新读取托管类型。".into());
        }
    }

    fn start(&mut self, source: Source) {
        let result = match &source {
            Source::File(path) => {
                let input = path.clone();
                self.job.start("ce-managed-file", move || {
                    let image = Snapshot::load(&input, 0)?;
                    inspect_managed(image.bytes())
                })
            }
            Source::Image(snapshot) => {
                let image = snapshot.clone();
                self.job.start("ce-managed-snapshot", move || {
                    inspect_managed(image.bytes())
                })
            }
        };
        match result {
            Ok(()) => {
                self.pending = Some(source);
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn view(&mut self, ui: &mut egui::Ui, image: Option<&Snapshot>) -> bool {
        self.verify_source(image);
        let mut open = false;
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                open = ui
                    .add_enabled(!self.running(), egui::Button::new("选择托管文件…"))
                    .clicked();
                if let Some(image) = image
                    && ui
                        .add_enabled(!self.running(), egui::Button::new("读取当前快照"))
                        .clicked()
                {
                    self.start(Source::Image(image.clone()));
                }
                if self.running() {
                    ui.spinner();
                } else if self.report.is_some() && ui.button("关闭类型表").clicked() {
                    *self = Self::default();
                }
                match &self.source {
                    Some(Source::File(path)) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        ui.label(theme::preview(&name, 40).as_ref())
                            .on_hover_text(path.display().to_string());
                    }
                    Some(Source::Image(_)) => {
                        ui.label("当前快照");
                    }
                    None => {
                        ui.label(theme::muted(
                            "只读浏览 .NET 程序集或单个 Java .class 的声明。",
                        ));
                    }
                }
                if let Some(report) = &self.report {
                    ui.separator();
                    ui.label(theme::mono(format!(
                        "{} {}",
                        report.file.format.label(),
                        report.file.version
                    )));
                    ui.label(theme::muted(format!(
                        "共 {} 个类型，{} 个成员",
                        report.file.types.len(),
                        report.count
                    )));
                }
            });
            if let Some(error) = &self.error {
                feedback(ui, error);
            }
        });
        if let Some(report) = &mut self.report {
            ui.add_space(6.0);
            theme::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                report.show(ui);
            });
        }
        open
    }
}

impl Report {
    fn new(file: ManagedFile) -> Self {
        let mut report = Self {
            count: file.member_count(),
            file,
            filter: String::new(),
            member: String::new(),
            rows: Vec::new(),
            selected: None,
            shown: Vec::new(),
            reset_types: true,
            reset_members: true,
        };
        report.filter_types();
        report
    }

    fn filter_types(&mut self) {
        let query = self.filter.trim();
        let member = self.member.trim();
        self.rows.clear();
        for (i, ty) in self.file.types.iter().enumerate() {
            if ty.name.contains(query)
                && (member.is_empty()
                    || ty
                        .fields
                        .iter()
                        .chain(&ty.methods)
                        .any(|m| m.name.contains(member)))
            {
                self.rows.push(i);
            }
        }
        let selected = self
            .selected
            .filter(|id| self.rows.contains(id))
            .or_else(|| {
                self.rows.iter().copied().find(|&i| {
                    let ty = &self.file.types[i];
                    !ty.fields.is_empty() || !ty.methods.is_empty()
                })
            })
            .or_else(|| self.rows.first().copied());
        self.select(selected);
        self.reset_types = true;
    }

    fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        self.shown.clear();
        self.reset_members = true;
        if let Some(i) = index {
            let ty = &self.file.types[i];
            for (method, members) in [(false, &ty.fields), (true, &ty.methods)] {
                for (j, entry) in members.iter().enumerate() {
                    if entry.name.contains(self.member.trim()) {
                        self.shown.push((method, j));
                    }
                }
            }
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let mut changed = ui
                .add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(215.0)
                        .char_limit(256)
                        .hint_text("类型名称 · 区分大小写"),
                )
                .changed();
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.member)
                        .desired_width(190.0)
                        .char_limit(256)
                        .hint_text("字段或方法名称"),
                )
                .changed();
            if ui.button("清空筛选").clicked() {
                self.filter.clear();
                self.member.clear();
                changed = true;
            }
            if changed {
                self.filter_types();
            }
            ui.label(theme::muted(format!("匹配 {} 个类型", self.rows.len())));
        });
        ui.separator();
        if self.rows.is_empty() {
            ui.label("没有匹配的类型或成员。");
            return;
        }
        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 130.).clamp(110., 1180.);
        let width = (ui.available_width() * 0.32).clamp(210., 570.);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(width);
                theme::section(ui, "类型 · 成员数");
                let row_height = ROW_HEIGHT.max(ui.spacing().interact_size.y);
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("managed_types")
                    .max_height(height + 26.)
                    .auto_shrink([false, false]);
                if std::mem::take(&mut self.reset_types) {
                    area = area.vertical_scroll_offset(0.);
                }
                area.show_rows(ui, row_height, self.rows.len(), |ui, range| {
                    for row in range {
                        let index = self.rows[row];
                        let ty = &self.file.types[index];
                        let choice = egui::Button::selectable(
                            self.selected == Some(index),
                            theme::mono(&ty.name),
                        )
                        .right_text(theme::muted(
                            (ty.fields.len() + ty.methods.len()).to_string(),
                        ))
                        .truncate();
                        let action = ui
                            .add_sized([ui.available_width() - 10., row_height], choice)
                            .on_hover_text(format!(
                                "{}\n标志 0x{:08X} · 双击复制类型名称",
                                ty.name, ty.flags
                            ));
                        if action.double_clicked() {
                            ui.ctx().copy_text(ty.name.clone());
                        }
                        if action.clicked() {
                            self.select(Some(index));
                        }
                    }
                });
            });
            let top = ui.cursor().left_top();
            ui.painter().vline(
                top.x,
                top.y..=top.y + height + 50.,
                egui::Stroke::new(1_f32, theme::LINE),
            );
            ui.add_space(3.);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                self.show_members(ui, height);
            });
        });
        ui.label(theme::muted(
            "悬停查看完整声明与标志，双击名称复制。只显示文件中的声明，不读取其他程序集。",
        ));
    }

    fn show_members(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(selected) = self.selected else {
            return;
        };
        let ty = &self.file.types[selected];
        ui.horizontal(|ui| {
            ui.label(theme::muted(format!(
                "字段 {} · 方法 {} · 显示 {}",
                ty.fields.len(),
                ty.methods.len(),
                self.shown.len()
            )));
            ui.add(egui::Label::new(theme::mono(&ty.name)).truncate())
                .on_hover_text(&ty.name);
        });
        let space = (ui.available_width() - 155.).max(200.);
        let widths = [55., 48., space * 0.39, space * 0.61];
        ui.horizontal(|ui| {
            for (column, text) in ["成员", "范围", "名称", "类型或签名"]
                .into_iter()
                .enumerate()
            {
                if column < 2 {
                    cell(ui, widths[column], theme::muted(text));
                } else {
                    declaration_cell(ui, widths[column], egui::Label::new(theme::muted(text)));
                }
            }
        });
        let mut area = egui::ScrollArea::vertical()
            .id_salt("managed_members")
            .max_height(height)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_members) {
            area = area.vertical_scroll_offset(0.);
        }
        area.show_rows(ui, ROW_HEIGHT, self.shown.len(), |ui, range| {
            for row in range {
                let (method, index) = self.shown[row];
                let member = if method {
                    &ty.methods[index]
                } else {
                    &ty.fields[index]
                };
                let scope = if member.is_static(self.file.format) {
                    "静态"
                } else {
                    "实例"
                };
                striped(ui, row, |ui| {
                    cell(
                        ui,
                        widths[0],
                        theme::muted(if method { "方法" } else { "字段" }),
                    );
                    cell(ui, widths[1], theme::muted(scope));
                    let name =
                        egui::Label::new(theme::mono(&member.name)).sense(egui::Sense::click());
                    if declaration_cell(ui, widths[2], name)
                        .on_hover_text(format!(
                            "{}\n标志 0x{:04X} · 双击复制声明",
                            member.name, member.flags
                        ))
                        .double_clicked()
                    {
                        ui.ctx()
                            .copy_text(format!("{}.{} {}", ty.name, member.name, member.signature));
                    }
                    declaration_cell(
                        ui,
                        widths[3],
                        egui::Label::new(theme::mono(&member.signature)),
                    )
                    .on_hover_text(&member.signature);
                });
            }
        });
    }
}

/// Align overloads to the same left edge, even when a long signature is elided.
fn declaration_cell(ui: &mut egui::Ui, width: f32, label: egui::Label) -> egui::Response {
    let size = egui::vec2(width, ROW_HEIGHT);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.add(label.truncate())
        },
    )
    .inner
}
