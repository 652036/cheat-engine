use crate::{
    FileTask, Studio, Tab, egui, invalid,
    theme::{self, ACCENT, AMBER, INK, LINE, MUTED, PANEL, SOFT, heading, mono, muted, quiet},
};
use ce_core::{
    Alignment, Error, FloatMode, Kind, Mode, Progress, Query, RangeSpec, Result, Search, SearchHit,
    Snapshot, ValueType, parse_address,
};
use egui::{
    Align, Color32, ComboBox, Frame, Key, Layout, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2,
};
use std::{
    collections::HashSet,
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

const ALL_NUMERIC_LABEL: &str = "全部数值";
const MAX_HISTORY: usize = 16;
const HISTORY_BYTES: usize = 768 * 1024 * 1024;
const KINDS: [Kind; 15] = [
    Kind::U8,
    Kind::U16,
    Kind::U32,
    Kind::U64,
    Kind::I8,
    Kind::I16,
    Kind::I32,
    Kind::I64,
    Kind::F32,
    Kind::F64,
    Kind::Utf8,
    Kind::Utf16,
    Kind::Bytes,
    Kind::Bits,
    Kind::Group,
];
const ALL_MODES: [Mode; 12] = [
    Mode::Exact,
    Mode::Between,
    Mode::Greater,
    Mode::Less,
    Mode::Unknown,
    Mode::Changed,
    Mode::Unchanged,
    Mode::Increased,
    Mode::Decreased,
    Mode::IncreasedBy,
    Mode::DecreasedBy,
    Mode::Refresh,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reference {
    #[default]
    Last,
    First,
    Saved,
}

impl Reference {
    const fn label(self) -> &'static str {
        match self {
            Self::Last => "上次扫描",
            Self::First => "首次扫描",
            Self::Saved => "已保存参照",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AlignInput {
    #[default]
    Any,
    Multiple,
    Suffix,
}

impl AlignInput {
    const fn label(self) -> &'static str {
        match self {
            Self::Any => "任意字节",
            Self::Multiple => "按倍数对齐",
            Self::Suffix => "地址后缀",
        }
    }
}

struct Draft {
    query: Query,
    reference: Reference,
    start: String,
    end: String,
    alignment: AlignInput,
    multiple: String,
    suffix: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            query: Query::default(),
            reference: Reference::Last,
            start: String::new(),
            end: String::new(),
            alignment: AlignInput::Any,
            multiple: "4".to_owned(),
            suffix: String::new(),
        }
    }
}

impl Draft {
    fn range(&self) -> Result<RangeSpec> {
        let address = |text: &str| -> Result<Option<u64>> {
            if text.trim().is_empty() {
                return Ok(None);
            }
            parse_address(text).map(Some)
        };
        let alignment = match self.alignment {
            AlignInput::Any => Alignment::Any,
            AlignInput::Multiple => Alignment::Multiple(
                self.multiple
                    .trim()
                    .parse()
                    .map_err(|_| invalid("对齐倍数需要十进制正整数。"))?,
            ),
            AlignInput::Suffix => Alignment::Suffix(self.suffix.trim().to_owned()),
        };
        Ok(RangeSpec {
            start: address(&self.start)?,
            end: address(&self.end)?,
            alignment,
        })
    }
}

struct ScanJob {
    receiver: Receiver<Result<Search>>,
    progress: Progress,
    started: Instant,
    mode: Mode,
    show_hex: bool,
}

struct ScanRecord {
    results: Search,
    mode: Option<Mode>,
    duration: Option<Duration>,
    show_hex: bool,
}

#[derive(Default)]
pub(super) struct Scanner {
    draft: Draft,
    history: Vec<ScanRecord>,
    cursor: usize,
    saved: Option<Snapshot>,
    saved_round: usize,
    job: Option<ScanJob>,
    selected: Option<usize>,
    first_row: Option<usize>,
    show_hex: bool,
}

impl Scanner {
    fn current(&self) -> Option<&ScanRecord> {
        self.history.get(self.cursor)
    }

    pub(super) fn result(&self) -> Option<&Search> {
        self.current().map(|record| &record.results)
    }

    pub(super) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn clear(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        self.history.clear();
        self.cursor = 0;
        self.saved = None;
        self.saved_round = 0;
        self.draft.reference = Reference::Last;
        self.selected = None;
        self.first_row = None;
        self.draft.query.mode = Mode::Exact;
    }

    pub(super) fn resume(&mut self, results: Search) {
        self.clear();
        self.draft = Draft::default();
        self.draft.query.mode = Mode::Refresh;
        self.insert(ScanRecord {
            results,
            mode: None,
            duration: None,
            show_hex: false,
        });
    }

    pub(super) fn matches_layout(&self, image: &Snapshot) -> bool {
        self.result()
            .is_some_and(|results| results.image().same_layout(image))
    }

    pub(super) fn tutorial_setup(&mut self, kind: Kind, mode: Mode, value: &str) {
        self.clear();
        self.draft = Draft::default();
        self.draft.query.kind = kind;
        self.draft.query.mode = mode;
        self.draft.query.value = value.to_owned();
        self.draft.alignment = if kind.is_numeric() {
            AlignInput::Multiple
        } else {
            AlignInput::Any
        };
    }

    pub(super) fn tutorial_refine(&mut self, mode: Mode) {
        if self.current().is_some() {
            self.draft.query.mode = mode;
        }
    }

    fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor;
        self.selected = None;
        self.first_row = Some(0);
        if let Some(record) = self.history.get(cursor) {
            self.show_hex = record.show_hex;
            self.draft.query.all_numeric = record.results.is_all();
            self.draft.query.kind = record
                .results
                .single_type()
                .map_or(Kind::U32, |ty| ty.kind());
            if !valid_mode(self.draft.query.kind, self.draft.query.mode, true) {
                self.draft.query.mode = Mode::Exact;
            }
        }
    }

    fn insert(&mut self, record: ScanRecord) {
        self.history.truncate(self.cursor.saturating_add(1));
        self.history.push(record);
        while self.history.len() > 1
            && (self.history.len() > MAX_HISTORY || self.history_size() > HISTORY_BYTES)
        {
            self.history.remove(0);
        }
        self.set_cursor(self.history.len() - 1);
    }

    fn history_size(&self) -> usize {
        let mut seen = HashSet::new();
        let samples = self
            .saved
            .iter()
            .chain(self.history.iter().flat_map(|record| {
                [
                    record.results.image(),
                    record.results.first_image(),
                    record.results.previous_image(),
                ]
            }))
            .filter(|image| seen.insert(image.bytes().as_ptr()))
            .map(Snapshot::len)
            .sum::<usize>();
        let candidates = self
            .history
            .iter()
            .map(|record| record.results.candidate_bytes())
            .sum::<usize>();
        samples.saturating_add(candidates)
    }
}

#[derive(Clone, Copy)]
enum ResultAction {
    Open(u64),
    Add(SearchHit),
}

#[derive(Default)]
struct ScannerActions {
    start: bool,
    clear: bool,
    load_next: bool,
    save_reference: bool,
    file: Option<FileTask>,
    result: Option<ResultAction>,
}

impl Studio {
    pub(super) fn start_scan(&mut self) {
        if self.scanner.running() || self.file_job.is_some() {
            return;
        }
        let Some(image) = self.snapshot().cloned() else {
            self.error("请先打开快照。");
            return;
        };
        let current = self.scanner.result().cloned();
        let mut query = self.scanner.draft.query.clone();
        if let Some(results) = current.as_ref() {
            query.all_numeric = results.is_all();
            if let Some(ty) = results.single_type() {
                query.kind = ty.kind();
            }
        }
        let reference = match self.scanner.draft.reference {
            Reference::Last => None,
            Reference::First => current
                .as_ref()
                .map(|results| results.first_image().clone()),
            Reference::Saved => self.scanner.saved.clone(),
        };
        let range = if current.is_none() {
            match self.scanner.draft.range() {
                Ok(range) => range,
                Err(error) => {
                    self.error(format!("地址范围无效 · {error}"));
                    return;
                }
            }
        } else {
            RangeSpec::default()
        };
        let (sender, receiver) = channel();
        let progress = Progress::default();
        let worker_progress = progress.clone();
        let mode = query.mode;
        let show_hex = query.hex && (query.kind.is_int() || query.all_numeric);
        match thread::Builder::new()
            .name("snapshot-scan".to_owned())
            .spawn(move || {
                let result = if let Some(current) = current {
                    current.next(&image, &query, reference.as_ref(), &worker_progress)
                } else {
                    Search::first(&image, &query, &range, &worker_progress)
                };
                let _ = sender.send(result);
            }) {
            Ok(_) => {
                self.scanner.job = Some(ScanJob {
                    receiver,
                    progress,
                    started: Instant::now(),
                    mode,
                    show_hex,
                });
                self.notice("正在扫描快照");
            }
            Err(error) => self.error(format!("无法启动扫描 · {error}")),
        }
    }

    pub(super) fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(job) = self.scanner.job.as_ref() else {
            return;
        };
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(42));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(invalid("扫描线程提前结束。")),
        };
        let ScanJob {
            started,
            mode,
            show_hex,
            ..
        } = self.scanner.job.take().expect("job present");
        match result {
            Ok(results) => {
                let count = theme::format_count(results.len());
                let duration = started.elapsed();
                self.scanner.insert(ScanRecord {
                    results,
                    mode: Some(mode),
                    duration: Some(duration),
                    show_hex,
                });
                self.notice(format!("扫描完成 · {count} 项匹配"));
            }
            Err(Error::Cancelled) => self.notice("扫描已取消"),
            Err(error) => self.error(format!("扫描失败 · {error}")),
        }
    }

    pub(super) fn scanner_view(&mut self, ui: &mut Ui) {
        if self.tutorial.is_some() {
            self.tutorial_banner(ui);
            ui.add_space(12.0);
        }
        let actions = draw_scanner(
            ui,
            &mut self.scanner,
            self.editor.as_ref().map(ce_core::Editor::image),
        );
        if actions.clear {
            self.scanner.clear();
            self.notice("扫描历史已清除。");
        }
        if actions.load_next {
            self.open_file_dialog(FileTask::OpenNext);
        }
        if let Some(task) = actions.file {
            self.open_file_dialog(task);
        }
        if actions.save_reference
            && let Some(image) = self.snapshot().cloned()
        {
            self.scanner.saved = Some(image);
            self.scanner.saved_round = self.scanner.result().map_or(0, Search::round);
            self.notice("当前快照已设为可重复使用的参照。");
        }
        if actions.start {
            self.start_scan();
        }
        if let Some(action) = actions.result {
            match action {
                ResultAction::Open(address) => self.open_memory_at(address),
                ResultAction::Add(SearchHit { address, ty }) => {
                    self.add_scan_entry(address, ty, self.scanner.show_hex && ty.kind().is_int());
                }
            }
        }
    }

    pub(super) fn scan_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Scan || self.snapshot().is_none() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F5)) {
            self.start_scan();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
            && let Some(job) = self.scanner.job.as_ref()
        {
            job.progress.cancel();
        }
    }
}

fn draw_scanner(ui: &mut Ui, scanner: &mut Scanner, image: Option<&Snapshot>) -> ScannerActions {
    let mut actions = ScannerActions::default();
    let width = ui.available_width();
    let height = ui.available_height();
    let gap = 14.0;
    let setup_width = (width * 0.275).clamp(259.0, 325.0);
    ui.spacing_mut().item_spacing.x = gap;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(setup_width, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(setup_width);
                theme::card().show(ui, |ui| {
                    ui.set_width(setup_width - 34.0);
                    ScrollArea::vertical()
                        .id_salt("scan-controls")
                        .auto_shrink([false, false])
                        .max_height((height - 34.0).max(80.0))
                        .show(ui, |ui| draw_setup(ui, scanner, &mut actions));
                });
            },
        );
        let results_width = width - setup_width - gap;
        ui.allocate_ui_with_layout(
            Vec2::new(results_width, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(results_width);
                theme::card().show(ui, |ui| {
                    ui.set_width(results_width - 34.0);
                    ui.set_min_height((height - 34.0).max(80.0));
                    draw_results(ui, scanner, image, &mut actions);
                });
            },
        );
    });
    actions
}

fn draw_setup(ui: &mut Ui, scanner: &mut Scanner, actions: &mut ScannerActions) {
    theme::section(ui, "扫描条件");
    ui.add_space(4.0);
    let found = scanner.current().is_some();
    let busy = scanner.running();
    let saved_available = scanner.saved.is_some();
    let width = ui.available_width();
    let draft = &mut scanner.draft;
    ui.add_enabled_ui(!busy, |ui| {
        field_label(ui, "数据类型");
        ui.add_enabled_ui(!found, |ui| {
            let mut selection = (!draft.query.all_numeric).then_some(draft.query.kind);
            ComboBox::from_id_salt("scan-kind")
                .width(width - 20.0)
                .selected_text(selection.map_or(ALL_NUMERIC_LABEL, kind_label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut selection, None, ALL_NUMERIC_LABEL)
                        .on_hover_text("同时扫描 u8、u16、u32、u64、f32、f64");
                    for kind in KINDS {
                        ui.selectable_value(&mut selection, Some(kind), kind_label(kind));
                    }
                });
            draft.query.all_numeric = selection.is_none();
            draft.query.kind = selection.unwrap_or(Kind::U32);
        });
        if !valid_mode(draft.query.kind, draft.query.mode, found) {
            draft.query.mode = Mode::Exact;
        }
        ui.add_space(3.0);
        field_label(ui, "匹配方式");
        ComboBox::from_id_salt("scan-mode")
            .width(width - 20.0)
            .selected_text(mode_label(draft.query.mode))
            .show_ui(ui, |ui| {
                for mode in ALL_MODES {
                    if valid_mode(draft.query.kind, mode, found) {
                        ui.selectable_value(&mut draft.query.mode, mode, mode_label(mode));
                    }
                }
            });
        ui.add_space(3.0);
        if takes_value(draft.query.mode) {
            ui.horizontal(|ui| {
                let label = if draft.query.mode == Mode::Between {
                    "下限"
                } else {
                    "搜索值"
                };
                field_label(ui, label);
                if draft.query.kind.is_int() && !(draft.query.percentage && found) {
                    let hex = ui.checkbox(&mut draft.query.hex, "十六进制");
                    if draft.query.all_numeric {
                        hex.on_hover_text("十六进制查询只匹配无符号整数。");
                    }
                }
            });
            let response = ui.add(
                TextEdit::singleline(&mut draft.query.value)
                    .id_salt("scan-value")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text(value_hint(draft.query.kind)),
            );
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                actions.start = true;
            }
            if draft.query.mode == Mode::Between {
                field_label(ui, "上限");
                let response = ui.add(
                    TextEdit::singleline(&mut draft.query.value2)
                        .id_salt("scan-upper-value")
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .hint_text("输入上限"),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    actions.start = true;
                }
            }
        }
        if found
            && matches!(
                draft.query.mode,
                Mode::Between | Mode::IncreasedBy | Mode::DecreasedBy
            )
            && draft.query.kind.is_numeric()
        {
            let old_percentage = draft.query.percentage;
            ui.checkbox(&mut draft.query.percentage, "按参照值的百分比");
            if draft.query.percentage && !old_percentage {
                draft.query.hex = false;
            }
        } else {
            draft.query.percentage = false;
        }
        if (draft.query.kind.is_float() || draft.query.all_numeric && !draft.query.hex)
            && draft.query.mode == Mode::Exact
        {
            field_label(ui, "浮点匹配精度");
            ComboBox::from_id_salt("float-mode")
                .width(width - 20.0)
                .selected_text(float_label(draft.query.float_mode))
                .show_ui(ui, |ui| {
                    for mode in [
                        FloatMode::Exact,
                        FloatMode::Rounded,
                        FloatMode::Extreme,
                        FloatMode::Truncated,
                    ] {
                        ui.selectable_value(&mut draft.query.float_mode, mode, float_label(mode));
                    }
                });
        }
        if matches!(draft.query.kind, Kind::Utf8 | Kind::Utf16) && draft.query.mode == Mode::Exact {
            ui.checkbox(&mut draft.query.case_sensitive, "区分大小写");
        }
        if !found && draft.query.kind == Kind::Bits {
            ui.horizontal(|ui| {
                field_label(ui, "起始位");
                ui.add(egui::DragValue::new(&mut draft.query.bit_start).range(0..=7));
            });
        }
        if draft.query.mode == Mode::Unknown && !draft.query.kind.is_numeric() {
            ui.horizontal(|ui| {
                field_label(ui, "固定长度");
                if draft.query.value_len == 0 {
                    draft.query.value_len = 1;
                }
                ui.add(egui::DragValue::new(&mut draft.query.value_len).range(1..=65536));
                ui.label(muted(length_unit(draft.query.kind)).small());
            });
        }
        if found {
            ui.add_space(4.0);
            field_label(ui, "比较参照");
            ComboBox::from_id_salt("scan-reference")
                .width(width - 20.0)
                .selected_text(draft.reference.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut draft.reference,
                        Reference::Last,
                        Reference::Last.label(),
                    );
                    ui.selectable_value(
                        &mut draft.reference,
                        Reference::First,
                        Reference::First.label(),
                    );
                    ui.add_enabled_ui(saved_available, |ui| {
                        ui.selectable_value(
                            &mut draft.reference,
                            Reference::Saved,
                            Reference::Saved.label(),
                        );
                    });
                });
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if let Some(job) = &scanner.job {
            if quiet(ui, "取消扫描").clicked() {
                job.progress.cancel();
            }
            ui.spinner();
        } else {
            let action = if found {
                "再次扫描"
            } else {
                "首次扫描"
            };
            if theme::primary_size(
                ui,
                action,
                Vec2::new(if found { width - 64.0 } else { width }, 38.0),
            )
            .on_hover_text("F5")
            .clicked()
            {
                actions.start = true;
            }
            if found
                && quiet(ui, "重置")
                    .on_hover_text("清除扫描历史与参照")
                    .clicked()
            {
                actions.clear = true;
            }
        }
    });
    ui.add_space(9.0);
    if found {
        ui.separator();
        ui.add_space(4.0);
        ui.add_enabled_ui(!busy, |ui| {
            if ui
                .add_sized([width, 31.0], egui::Button::new("载入下一份快照…"))
                .clicked()
            {
                actions.load_next = true;
            }
            if ui
                .add_sized([width, 31.0], egui::Button::new("保存当前快照为参照"))
                .clicked()
            {
                actions.save_reference = true;
            }
            if saved_available {
                ui.label(muted(format!("已保存 · 第 {} 轮", scanner.saved_round)).small());
            }
        });
    } else {
        ui.separator();
        ui.add_space(2.0);
        ui.add_enabled_ui(!busy, |ui| {
            egui::CollapsingHeader::new(heading("地址范围与对齐", 13.0))
                .id_salt("scan-range-options")
                .default_open(true)
                .show(ui, |ui| draw_range(ui, draft));
        });
    }
}

fn draw_range(ui: &mut Ui, draft: &mut Draft) {
    let widths = ((ui.available_width() - 8.0) / 2.0).max(70.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            field_label(ui, "从地址");
            ui.add(
                TextEdit::singleline(&mut draft.start)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(widths - 8.0)
                    .hint_text("起始"),
            );
        });
        ui.vertical(|ui| {
            field_label(ui, "到地址");
            ui.add(
                TextEdit::singleline(&mut draft.end)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(widths - 8.0)
                    .hint_text("末尾"),
            );
        });
    });
    ui.add_space(3.0);
    ComboBox::from_id_salt("scan-alignment")
        .width(ui.available_width() - 21.0)
        .selected_text(draft.alignment.label())
        .show_ui(ui, |ui| {
            for alignment in [AlignInput::Any, AlignInput::Multiple, AlignInput::Suffix] {
                ui.selectable_value(&mut draft.alignment, alignment, alignment.label());
            }
        });
    match draft.alignment {
        AlignInput::Any => {}
        AlignInput::Multiple => {
            ui.add(
                TextEdit::singleline(&mut draft.multiple)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text("十进制倍数"),
            );
        }
        AlignInput::Suffix => {
            ui.add(
                TextEdit::singleline(&mut draft.suffix)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .hint_text("十六进制后缀"),
            );
        }
    }
    ui.label(muted("地址以十六进制填写，留空使用完整快照。").small());
}

fn draw_results(
    ui: &mut Ui,
    scanner: &mut Scanner,
    image: Option<&Snapshot>,
    actions: &mut ScannerActions,
) {
    let results = scanner.result().cloned();
    let width = ui.available_width();
    ui.horizontal(|ui| {
        theme::section(ui, "扫描结果");
        if let Some(result) = results.as_ref() {
            Frame::new()
                .fill(SOFT)
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    ui.label(mono(theme::format_count(result.len())).color(ACCENT));
                });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.menu_button("扫描会话", |ui| {
                if ui.button("打开扫描会话…").clicked() {
                    actions.file = Some(FileTask::OpenScanSession);
                    ui.close();
                }
                if ui
                    .add_enabled(
                        results.is_some() && !scanner.running(),
                        egui::Button::new("保存扫描会话…"),
                    )
                    .clicked()
                {
                    actions.file = Some(FileTask::SaveScanSession);
                    ui.close();
                }
            });
            if let Some(record) = scanner.current() {
                let label = record.mode.map_or("从会话恢复", mode_label);
                let item =
                    ui.label(muted(format!("第 {} 轮　{label}", record.results.round())).small());
                if let Some(duration) = record.duration {
                    item.on_hover_text(format!("用时 {} 毫秒", duration.as_millis()));
                }
            }
        });
    });
    ui.add_space(5.0);
    if let Some(job) = scanner.job.as_ref() {
        let fraction = job.progress.fraction();
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(width)
                .fill(ACCENT)
                .text(format!("扫描中 · {:.0}%", fraction * 100.0)),
        );
        ui.add_space(4.0);
    }
    let Some(results) = results else {
        empty_results(ui, scanner.running(), false);
        return;
    };
    let busy = scanner.running();
    let is_all = results.is_all();
    let selected = scanner.selected.and_then(|index| results.hit(index));
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!busy && scanner.cursor > 0, egui::Button::new("← 上一轮"))
            .clicked()
        {
            scanner.set_cursor(scanner.cursor - 1);
        }
        if ui
            .add_enabled(
                !busy && scanner.cursor + 1 < scanner.history.len(),
                egui::Button::new("下一轮 →"),
            )
            .clicked()
        {
            scanner.set_cursor(scanner.cursor + 1);
        }
        if is_all || results.single_type().is_some_and(|ty| ty.kind().is_int()) {
            ui.checkbox(&mut scanner.show_hex, "十六进制");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("＋ 加入地址表"))
                .clicked()
                && let Some(hit) = selected
            {
                actions.result = Some(ResultAction::Add(hit));
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("查看内存"))
                .clicked()
                && let Some(SearchHit { address, .. }) = selected
            {
                actions.result = Some(ResultAction::Open(address));
            }
        });
    });
    ui.add_space(5.0);
    if results.is_empty() {
        empty_results(ui, busy, true);
        return;
    }
    let heights = (ui.available_height() - 33.0).max(80.0);
    let widths = result_columns(width, is_all);
    Frame::new().fill(SOFT).corner_radius(5).show(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::hover());
        row_cells(
            ui,
            rect,
            widths,
            [
                heading("地址", 12.0).color(ACCENT),
                heading("类型", 12.0).color(ACCENT),
                heading("当前值", 12.0).color(ACCENT),
                heading("比较参照", 12.0).color(ACCENT),
                heading("首次值", 12.0).color(ACCENT),
            ],
        );
    });

    let row_height = 29.0;
    let focus_id = ui.make_persistent_id("scan-result-focus");
    if ui.memory(|m| m.has_focus(focus_id)) {
        ui.input_mut(|input| {
            let step = if input.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                Some(1)
            } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                Some(-1)
            } else {
                None
            };
            if let Some(step) = step {
                let index = scanner
                    .selected
                    .unwrap_or(0)
                    .saturating_add_signed(step)
                    .min(results.len().saturating_sub(1));
                scanner.selected = Some(index);
                scanner.first_row = Some(index.saturating_sub(3));
            }
            if input.consume_key(egui::Modifiers::NONE, Key::Enter)
                && let Some(address) = scanner.selected.and_then(|index| results.address(index))
            {
                actions.result = Some(ResultAction::Open(address));
            }
        });
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = ScrollArea::vertical()
            .id_salt("scan-results-table")
            .max_height(heights - 30.0)
            .auto_shrink([false, false]);
        if let Some(first) = scanner.first_row.take() {
            scroll = scroll.vertical_scroll_offset(first as f32 * row_height);
        }
        scroll.show_rows(ui, row_height, results.len(), |ui, indices| {
            let image = image.unwrap_or_else(|| results.image());
            for index in indices {
                let Some(hit) = results.hit(index) else {
                    continue;
                };
                let SearchHit { address, ty } = hit;
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_height),
                    Sense::click(),
                );
                let selected = scanner.selected == Some(index);
                if response.clicked() || response.secondary_clicked() {
                    scanner.selected = Some(index);
                    ui.memory_mut(|memory| memory.request_focus(focus_id));
                }
                if response.double_clicked() {
                    actions.result = Some(ResultAction::Open(address));
                }
                response.context_menu(|ui| {
                    if ui.button("查看内存").clicked() {
                        actions.result = Some(ResultAction::Open(address));
                        ui.close();
                    }
                    if ui.button("加入地址表").clicked() {
                        actions.result = Some(ResultAction::Add(hit));
                        ui.close();
                    }
                    if ui.button("复制地址").clicked() {
                        ui.ctx().copy_text(format!("{address:X}"));
                        ui.close();
                    }
                });
                if selected || response.hovered() {
                    ui.painter().rect_filled(rect, 0, SOFT);
                    if selected {
                        let marker = Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height()));
                        ui.painter().rect_filled(marker, 0, ACCENT);
                    }
                } else if index % 2 != 0 {
                    ui.painter()
                        .rect_filled(rect, 0, ui.visuals().faint_bg_color);
                }
                let hex = scanner.show_hex && ty.kind().is_int();
                let current = snapshot_value(image, address, ty, hex);
                let comparison = snapshot_value(results.previous_image(), address, ty, hex);
                let first = snapshot_value(results.first_image(), address, ty, hex);
                let changed = results.round() > 1 && current != comparison;
                row_cells(
                    ui,
                    rect,
                    result_columns(rect.width(), is_all),
                    [
                        mono(format!("{address:016X}")).color(ACCENT),
                        mono(if is_all {
                            ty.kind().to_string()
                        } else {
                            String::new()
                        })
                        .color(MUTED),
                        mono(current).color(if changed { AMBER } else { INK }),
                        mono(if results.round() == 1 {
                            "—".into()
                        } else {
                            comparison
                        })
                        .color(MUTED),
                        mono(first).color(MUTED),
                    ],
                );
                ui.painter().line_segment(
                    [rect.left_bottom(), rect.right_bottom()],
                    Stroke::new(0.5_f32, LINE),
                );
            }
        });
    });
    ui.add_space(4.0);
    ui.label(muted("双击结果查看内存，右键复制地址。").small());
}

fn field_label(ui: &mut Ui, label: &str) {
    ui.label(heading(label, 12.0).color(MUTED));
}

fn snapshot_value(image: &Snapshot, address: u64, ty: ValueType, hex: bool) -> String {
    // Results may contain very long strings or byte patterns. Bound the work per visible cell.
    const PREVIEW_BYTES: usize = 96;
    if ty.width() > PREVIEW_BYTES {
        return image.read(address, PREVIEW_BYTES).map_or_else(
            |_| "—".into(),
            |bytes| {
                let mut text = match ty.kind() {
                    Kind::Utf8 => String::from_utf8_lossy(
                        bytes.split(|&byte| byte == 0).next().unwrap_or_default(),
                    )
                    .into_owned(),
                    Kind::Utf16 => {
                        let units = bytes
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(u16::from_le_bytes)
                            .take_while(|&unit| unit != 0)
                            .collect::<Vec<_>>();
                        String::from_utf16_lossy(&units)
                    }
                    _ => bytes
                        .iter()
                        .take(12)
                        .map(|byte| format!("{byte:02X}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                };
                text.push('…');
                text
            },
        );
    }
    image
        .read(address, ty.width())
        .and_then(|bytes| ty.format(bytes, hex))
        .unwrap_or_else(|_| "—".to_owned())
}

fn result_columns(width: f32, is_all: bool) -> [f32; 5] {
    let address = (width * if is_all { 0.25 } else { 0.30 }).max(146.0);
    let kind = if is_all { 62.0 } else { 0.0 };
    let value = (width - address - kind) / 3.0;
    [address, kind, value, value, value]
}

fn row_cells(ui: &mut Ui, rect: Rect, widths: [f32; 5], values: [RichText; 5]) {
    let mut x = rect.left();
    for (width, value) in widths
        .into_iter()
        .zip(values)
        .filter(|(width, _)| *width > 0.0)
    {
        let cell = Rect::from_min_size(
            Pos2::new(x + 9.0, rect.top()),
            Vec2::new((width - 17.0).max(10.0), rect.height()),
        );
        ui.put(cell, egui::Label::new(value).truncate());
        x += width;
    }
}

fn empty_results(ui: &mut Ui, busy: bool, empty_match: bool) {
    let size = Vec2::new(ui.available_width(), ui.available_height().max(130.0));
    ui.allocate_ui_with_layout(
        size,
        Layout::centered_and_justified(egui::Direction::TopDown),
        |ui| {
            ui.vertical_centered(|ui| {
                if busy {
                    ui.spinner();
                    ui.label(heading("正在查找匹配项", 16.0));
                    ui.label(muted("可在扫描条件中取消。").small());
                } else {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(58.0, 45.0), Sense::hover());
                    let center = rect.center();
                    let stroke = Stroke::new(1.0_f32, Color32::from_rgb(172, 193, 172));
                    for (offset, width) in [(-11.0, 34.0), (-1.0, 28.0), (9.0, 20.0)] {
                        let row = Rect::from_center_size(
                            center + Vec2::new(-4.0, offset),
                            Vec2::new(width, 5.0),
                        );
                        ui.painter().rect_filled(row, 2, SOFT);
                        ui.painter()
                            .rect_stroke(row, 2, stroke, egui::StrokeKind::Inside);
                    }
                    let lens = center + Vec2::new(11.0, 3.0);
                    ui.painter()
                        .circle(lens, 10.0, PANEL, Stroke::new(1.5_f32, ACCENT));
                    ui.painter().line_segment(
                        [lens + Vec2::new(7.0, 7.0), lens + Vec2::new(14.0, 14.0)],
                        Stroke::new(1.5_f32, ACCENT),
                    );
                    let (title, hint) = if empty_match {
                        (
                            "没有匹配项",
                            "使用“上一轮”恢复候选地址，或重置后调整扫描条件。",
                        )
                    } else {
                        (
                            "等待首次扫描",
                            "选择扫描条件后点击“首次扫描”，匹配的地址和值会显示在这里。",
                        )
                    };
                    ui.label(heading(title, 18.0));
                    ui.label(muted(hint).small());
                }
            });
        },
    );
}

pub(crate) const fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::U8 => "无符号 8 位（u8）",
        Kind::U16 => "无符号 16 位（u16）",
        Kind::U32 => "无符号 32 位（u32）",
        Kind::U64 => "无符号 64 位（u64）",
        Kind::I8 => "有符号 8 位（i8）",
        Kind::I16 => "有符号 16 位（i16）",
        Kind::I32 => "有符号 32 位（i32）",
        Kind::I64 => "有符号 64 位（i64）",
        Kind::F32 => "单精度浮点（f32）",
        Kind::F64 => "双精度浮点（f64）",
        Kind::Utf8 => "UTF-8 字符串",
        Kind::Utf16 => "UTF-16 LE 字符串",
        Kind::Bytes => "字节序列（AOB）",
        Kind::Bits => "位序列",
        Kind::Group => "组合模式",
    }
}

const fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Exact => "精确值",
        Mode::Between => "介于两值之间",
        Mode::Greater => "大于",
        Mode::Less => "小于",
        Mode::Unknown => "未知初始值",
        Mode::Changed => "已改变",
        Mode::Unchanged => "未改变",
        Mode::Increased => "已增加",
        Mode::Decreased => "已减少",
        Mode::IncreasedBy => "增加指定幅度",
        Mode::DecreasedBy => "减少指定幅度",
        Mode::Refresh => "刷新当前候选地址",
    }
}

const fn float_label(mode: FloatMode) -> &'static str {
    match mode {
        FloatMode::Exact => "二进制精确",
        FloatMode::Rounded => "四舍五入",
        FloatMode::Extreme => "扩展容差",
        FloatMode::Truncated => "截断",
    }
}

fn valid_mode(kind: Kind, mode: Mode, next: bool) -> bool {
    match mode {
        Mode::Exact => true,
        Mode::Between | Mode::Greater | Mode::Less => kind.is_numeric(),
        Mode::Unknown => !next && kind != Kind::Group,
        Mode::Changed | Mode::Unchanged | Mode::Refresh => next,
        Mode::Increased | Mode::Decreased | Mode::IncreasedBy | Mode::DecreasedBy => {
            next && kind.is_numeric()
        }
    }
}

const fn takes_value(mode: Mode) -> bool {
    matches!(
        mode,
        Mode::Exact
            | Mode::Between
            | Mode::Greater
            | Mode::Less
            | Mode::IncreasedBy
            | Mode::DecreasedBy
    )
}

const fn value_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Bytes => "48 8B ?? ?F",
        Kind::Bits => "101?01",
        Kind::Group => "4:100 2:* f:1.25",
        Kind::Utf8 | Kind::Utf16 => "输入要搜索的文本",
        _ => "输入数值",
    }
}

const fn length_unit(kind: Kind) -> &'static str {
    match kind {
        Kind::Bits => "位",
        Kind::Utf16 => "个 UTF-16 码元",
        _ => "字节",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_uses_absolute_ranges_and_hex_address_inputs() -> Result<()> {
        let draft = Draft {
            start: "0x123".into(),
            end: "$ABC".into(),
            alignment: AlignInput::Suffix,
            suffix: "0A".into(),
            ..Draft::default()
        };
        let range = draft.range()?;
        assert_eq!(range.start, Some(0x123));
        assert_eq!(range.end, Some(0xABC));
        assert!(matches!(range.alignment, Alignment::Suffix(ref tail) if tail == "0A"));
        Ok(())
    }

    #[test]
    fn large_values_render_short_previews_without_losing_source_bytes() -> Result<()> {
        let bytes = vec![0xCD; 4096];
        let image = Snapshot::new(1, bytes.clone())?;
        let ty = ValueType::new(Kind::Bytes, bytes.len())?;
        let output = snapshot_value(&image, 1, ty, false);
        assert_eq!(output, "CD CD CD CD CD CD CD CD CD CD CD CD…");
        assert_eq!(image.read(1, bytes.len())?, bytes);
        assert_eq!(theme::preview(&"练习".repeat(2048), 5), "练习练习练…");
        Ok(())
    }

    #[test]
    fn history_can_revisit_and_branch_between_rounds() -> Result<()> {
        let initial = Snapshot::new(0, vec![1, 1, 4, 0])?;
        let changed = Snapshot::new(0, vec![1, 2, 4, 0])?;
        let query = Query {
            kind: Kind::U8,
            value: "1".to_owned(),
            ..Query::default()
        };
        let first = Search::first(
            &initial,
            &query,
            &RangeSpec::default(),
            &Progress::default(),
        )?;
        let next = first.next(
            &changed,
            &Query {
                kind: Kind::U8,
                mode: Mode::Changed,
                ..Query::default()
            },
            None,
            &Progress::default(),
        )?;
        let mut scanner = Scanner::default();
        for (results, mode) in [(first, Mode::Exact), (next.clone(), Mode::Changed)] {
            scanner.insert(ScanRecord {
                results,
                mode: Some(mode),
                duration: Some(Duration::ZERO),
                show_hex: false,
            });
        }
        assert_eq!(scanner.result().unwrap().address(0), Some(1));
        scanner.set_cursor(0);
        assert_eq!(scanner.result().unwrap().len(), 2);
        scanner.insert(ScanRecord {
            results: next,
            mode: Some(Mode::Changed),
            duration: Some(Duration::ZERO),
            show_hex: false,
        });
        assert_eq!(scanner.history.len(), 2);
        Ok(())
    }
}
