//! Selection, query and results stay tied to the indexed dump, independent of
//! the current editor. Loading one result follows the shell's normal dirty guard.

use super::super::{ROW_HEIGHT, cell, labels, striped};
use super::{DumpEvent, DumpView};
use crate::{
    theme,
    views::{VALUE_KINDS, hex_field, kind_label},
};
use ce_core::{
    DumpFile, DumpHit, DumpScan, DumpScanOptions, DumpScanProgress, Error, Kind, LegacyEncoding,
    MAX_DUMP_SCAN_RESULTS, Query, Result, parse_address,
};
use eframe::egui;
use std::sync::Arc;

const CONTEXT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Current,
    List,
    All,
}

#[derive(Default)]
pub(super) struct DumpSearch {
    pub(super) open: bool,
    scope: Scope,
    list: String,
    query: Query,
    start: String,
    end: String,
    options: DumpScanOptions,
    pub(super) progress: Option<DumpScanProgress>,
    pub(super) result: Option<DumpScan>,
    last_selected: usize,
}

impl Drop for DumpSearch {
    fn drop(&mut self) {
        if let Some(progress) = &self.progress {
            progress.cancel();
        }
    }
}

fn optional_address(input: &str) -> Result<Option<u64>> {
    if input.trim().is_empty() {
        Ok(None)
    } else {
        parse_address(input).map(Some)
    }
}

impl DumpSearch {
    fn options(&self, selected: usize) -> Result<DumpScanOptions> {
        let regions = match self.scope {
            Scope::Current => vec![selected],
            Scope::All => Vec::new(),
            Scope::List => {
                let list = self
                    .list
                    .split(|ch: char| ch == ',' || ch == '，' || ch.is_whitespace())
                    .filter(|item| !item.is_empty())
                    .map(|item| {
                        item.parse()
                            .map_err(|_| Error::Invalid("段编号应为十进制整数".into()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                if list.is_empty() {
                    return Err(Error::Invalid("请填写至少一个段编号".into()));
                }
                list
            }
        };
        Ok(DumpScanOptions {
            regions,
            start: optional_address(&self.start)?,
            end: optional_address(&self.end)?,
            alignment: self.options.alignment,
            limit: self.options.limit,
        })
    }

    fn controls(&mut self, ui: &mut egui::Ui, selected: usize) -> bool {
        let mut edited = self.scope == Scope::Current && self.last_selected != selected;
        self.last_selected = selected;
        let mut begin = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("范围");
            edited |= ui
                .selectable_value(
                    &mut self.scope,
                    Scope::Current,
                    format!("选中段 #{selected}"),
                )
                .changed();
            edited |= ui
                .selectable_value(&mut self.scope, Scope::All, "全部有数据段")
                .changed();
            edited |= ui
                .selectable_value(&mut self.scope, Scope::List, "指定段")
                .changed();
            if self.scope == Scope::List {
                edited |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.list)
                            .desired_width(155.0)
                            .hint_text("段编号，如 0,2,4")
                            .char_limit(4096),
                    )
                    .changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("地址");
            edited |= ui
                .add(hex_field(&mut self.start, "起始（可空）", 143.0))
                .changed();
            ui.label("至");
            edited |= ui
                .add(hex_field(&mut self.end, "末尾（可空）", 143.0))
                .changed();
            ui.label("对齐");
            edited |= ui
                .add(egui::DragValue::new(&mut self.options.alignment).range(1..=u64::MAX))
                .changed();
            ui.label("保留前");
            edited |= ui
                .add(egui::DragValue::new(&mut self.options.limit).range(0..=MAX_DUMP_SCAN_RESULTS))
                .on_hover_text("最多 100000 条。输入 0 只统计数量。")
                .changed();
            ui.label("条");
        });
        ui.horizontal_wrapped(|ui| {
            let query = &mut self.query;
            ui.label("类型");
            egui::ComboBox::from_id_salt("dump_query_kind")
                .width(133.0)
                .selected_text(kind_label(query.kind))
                .show_ui(ui, |ui| {
                    if let Some(kind) = crate::views::custom::options(ui, query.kind) {
                        query.kind = kind;
                        query.hex = false;
                        query.bit_start = 0;
                        edited = true;
                    }
                    for kind in VALUE_KINDS
                        .into_iter()
                        .chain(LegacyEncoding::ALL.map(Kind::CodePage))
                    {
                        if ui
                            .selectable_value(&mut query.kind, kind, kind_label(kind))
                            .changed()
                        {
                            query.hex = false;
                            query.bit_start = 0;
                            query.case_sensitive = true;
                            edited = true;
                        }
                    }
                });
            edited |= crate::views::custom::editor(ui, &mut query.kind);
            let value = ui.add(
                egui::TextEdit::singleline(&mut query.value)
                    .desired_width(224.0)
                    .hint_text("查找值或字节模式")
                    .char_limit(65_536),
            );
            edited |= value.changed();
            if query.kind.is_numeric() {
                edited |= ui.checkbox(&mut query.hex, "十六进制").changed();
            } else if query.kind == Kind::Bits {
                ui.label("起始位");
                edited |= ui
                    .add(egui::DragValue::new(&mut query.bit_start).range(0..=7))
                    .changed();
            } else if query.kind.is_text() {
                edited |= ui
                    .checkbox(&mut query.case_sensitive, "区分大小写")
                    .changed();
            }
            begin = theme::primary(ui, "开始查找").clicked()
                || value.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        });
        if edited {
            self.result = None;
        }
        begin
    }
}

impl DumpView {
    pub(super) fn search_panel(&mut self, ui: &mut egui::Ui, file: Arc<DumpFile>, name: &str) {
        let busy = self.running();
        let begin = ui
            .add_enabled_ui(!busy, |ui| self.search.controls(ui, self.selected))
            .inner;
        if begin {
            self.search.result = None;
            self.error = self
                .start_search(Arc::clone(&file))
                .err()
                .map(|error| error.to_string());
        }
        ui.separator();
        if let Some(progress) = &self.search.progress {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::ProgressBar::new(progress.fraction())
                        .desired_width(310.0)
                        .show_percentage(),
                );
                if ui
                    .add_enabled(!progress.is_cancelled(), egui::Button::new("停止查找"))
                    .clicked()
                {
                    progress.cancel();
                }
            });
            return;
        }
        let Some(result) = &self.search.result else {
            ui.label(theme::muted("只查找当前转储中已捕获的字节。地址为十六进制，匹配不会跨段，对齐以原虚拟地址为准。"));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            theme::section(ui, &format!("{} 条命中", result.count));
            ui.label(theme::muted(format!(
                "{} 段 · 每项 {} 字节 · 已保留 {} 条",
                result.regions_scanned,
                result.width,
                result.hits.len()
            )));
            if result.truncated {
                ui.label(egui::RichText::new("已达显示上限").color(theme::AMBER));
            }
        });
        if result.hits.is_empty() {
            return;
        }
        ui.label(theme::muted("单击地址载入该段并跳转。大段只载入命中周围最多 16 MiB。超过 64 字节的值显示前 64 字节。"));
        let hit = ui.add_enabled_ui(!busy, |ui| results(ui, result)).inner;
        if let Some(hit) = hit {
            let width = result.width;
            let label = format!(
                "{} · 段 #{} · {:X}",
                theme::preview(name, 42),
                hit.region,
                hit.address
            );
            self.error = self
                .job
                .start("ce-load-dump-hit", move || {
                    let image = file.hit_snapshot(&hit, width, CONTEXT_BYTES)?;
                    Ok(DumpEvent::OpenHit(image, label, hit.address))
                })
                .err()
                .map(|error| error.to_string());
        }
    }

    fn start_search(&mut self, file: Arc<DumpFile>) -> Result<()> {
        let options = self.search.options(self.selected)?;
        let query = self.search.query.clone();
        let progress = DumpScanProgress::default();
        let worker = progress.clone();
        self.job.start("ce-dump-search", move || {
            file.scan(&query, &options, &worker).map(DumpEvent::Matches)
        })?;
        self.search.progress = Some(progress);
        Ok(())
    }
}

fn results(ui: &mut egui::Ui, result: &DumpScan) -> Option<DumpHit> {
    let mut selected = None;
    let columns = [
        66.0,
        151.0,
        137.0,
        (ui.available_width() - 399.0).max(120.0),
    ];
    labels(ui, &columns, ["段号", "虚拟地址", "段内偏移", "值"]);
    let height = (ui.clip_rect().bottom() - ui.cursor().top() - 16.0).clamp(100.0, 920.0);
    egui::ScrollArea::vertical()
        .id_salt("dump_hits")
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, ROW_HEIGHT, result.hits.len(), |ui, range| {
            for row in range {
                let hit = &result.hits[row];
                striped(ui, row, |ui| {
                    cell(ui, columns[0], theme::mono(hit.region.to_string()));
                    let label = theme::mono(format!("{:016X}", hit.address));
                    let response = ui.add_sized(
                        [columns[1], ROW_HEIGHT],
                        egui::Button::new(label).frame(false),
                    );
                    if response.clicked() {
                        selected = Some(hit.clone());
                    }
                    response.context_menu(|ui| {
                        if ui.button("复制地址").clicked() {
                            ui.ctx().copy_text(format!("{:X}", hit.address));
                            ui.close();
                        }
                    });
                    cell(ui, columns[2], theme::mono(format!("{:X}", hit.offset)));
                    let text = hit.value.escape_debug().to_string();
                    let preview = if hit.value_truncated {
                        format!("{text} …")
                    } else {
                        text
                    };
                    cell(ui, columns[3], theme::mono(&preview)).on_hover_text(preview);
                });
            }
        });
    selected
}
