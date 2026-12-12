mod source;

use super::*;
use crate::theme;
use ce_core::debugger::{Breakpoint, Condition, StepMode, Trigger};
use egui::{Align, Button, Label, Layout, RichText, ScrollArea, TextEdit, Ui, Vec2};

#[derive(Default, Clone, Copy, PartialEq)]
enum RuleType {
    #[default]
    Label,
    Line,
    Change,
}

impl RuleType {
    fn name(self) -> &'static str {
        match self {
            Self::Label => "检查点",
            Self::Line => "源码行",
            Self::Change => "变量变化",
        }
    }
}

#[derive(Default)]
pub(super) struct RuleForm {
    kind: RuleType,
    name: String,
    line: u32,
    condition: String,
    error: String,
}

impl RuleForm {
    fn create(&self) -> Result<DebugCommand> {
        let name = self.name.trim().to_owned();
        let trigger = match self.kind {
            RuleType::Label => Trigger::Label { label: name },
            RuleType::Line => Trigger::Line {
                file: name,
                line: self.line,
            },
            RuleType::Change => Trigger::Change { variable: name },
        };
        let condition = (!self.condition.trim().is_empty())
            .then(|| self.condition.parse::<Condition>())
            .transpose()?;
        let breakpoint = Breakpoint { trigger, condition };
        breakpoint.validate()?;
        Ok(DebugCommand::Add { breakpoint })
    }

    fn ui(&mut self, ui: &mut Ui, state: &DebugState, enabled: bool) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            theme::section(ui, "断点与观察点");
            ui.label(theme::muted(format!("{} / 64", state.rules.len())));
            if ui
                .add_enabled(enabled && !state.rules.is_empty(), Button::new("清空"))
                .clicked()
            {
                action = Some(Action::Control(DebugCommand::Clear));
            }
        });
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("debug-rule")
                    .width(86.0)
                    .selected_text(self.kind.name())
                    .show_ui(ui, |ui| {
                        for kind in [RuleType::Label, RuleType::Line, RuleType::Change] {
                            if ui
                                .selectable_value(&mut self.kind, kind, kind.name())
                                .changed()
                            {
                                self.name.clear();
                                self.error.clear();
                            }
                        }
                    });
                let hint = match self.kind {
                    RuleType::Change => "变量名，如 health",
                    RuleType::Label => "检查点名，如 applied",
                    RuleType::Line => "上报的源文件名",
                };
                let width = ui.available_width()
                    - if self.kind == RuleType::Line {
                        104.0
                    } else {
                        1.0
                    };
                ui.add(
                    TextEdit::singleline(&mut self.name)
                        .hint_text(hint)
                        .desired_width(width.max(80.0))
                        .char_limit(256),
                );
                if self.kind == RuleType::Line {
                    ui.label("行");
                    ui.add(egui::DragValue::new(&mut self.line).range(1..=u32::MAX));
                }
            });
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 82.0).max(120.0);
                ui.add(
                    TextEdit::singleline(&mut self.condition)
                        .hint_text("可选条件，如 health <= 73")
                        .desired_width(width)
                        .char_limit(2048),
                );
                if ui.button("添加断点").clicked() {
                    match self.create() {
                        Ok(command) => {
                            self.error.clear();
                            action = Some(Action::Control(command));
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
            });
        });
        if !self.error.is_empty() {
            ui.colored_label(theme::ERROR, &self.error);
        }
        if state.rules.is_empty() {
            ui.label(theme::muted("点击变量旁的「观察」可在其下次变化时暂停。"));
        }
        for rule in &state.rules {
            let bp = &rule.breakpoint;
            let condition = bp
                .condition
                .as_ref()
                .map_or_else(String::new, |v| format!("  当 {v}"));
            let label = format!("#{}   {}{condition}", rule.id, bp.trigger);
            ui.horizontal(|ui| {
                ui.add_sized(
                    [ui.available_width() - 56.0, 22.0],
                    Label::new(&label).truncate(),
                )
                .on_hover_text(label);
                if ui.add_enabled(enabled, Button::new("移除")).clicked() {
                    action = Some(Action::Control(DebugCommand::Remove { id: rule.id }));
                }
            });
        }
        action
    }
}

enum Action {
    Replace(Replacement),
    Open,
    Save,
    Stop,
    List,
    Link,
    Control(DebugCommand),
}

impl Studio {
    pub(crate) fn debugger_view(&mut self, ui: &mut Ui) {
        if self.debugger.directory.is_empty()
            && self.debugger.targets.is_none()
            && !self.debugger.listing
        {
            self.debugger.directory = self.file_directory.to_string_lossy().into_owned();
        }
        let action = self.debugger.draw(ui);
        match action {
            Some(Action::Replace(replacement)) => self.request_debug_change(replacement),
            Some(Action::Open) => self.open_file_dialog(FileTask::OpenDebug),
            Some(Action::Save) => self.open_file_dialog(FileTask::SaveTrace),
            Some(Action::List) => self.discover_debug_targets(),
            Some(Action::Stop) => self.stop_debug_demo(),
            Some(Action::Link) => {
                if let Some(target) = self.debugger.target()
                    && let Some(id) = target.state.linked_buffer
                {
                    self.connect_live_checked(linked_buffer_path(&target.path), Some(id));
                }
            }
            Some(Action::Control(command)) => self.send_debug_command(command),
            None => {}
        }
        if self.debugger.job.is_some() || self.debugger.replay_at.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(20));
        }
        if self.debugger.pending.is_some() {
            let mut discard = false;
            let modal = egui::Modal::new(egui::Id::new("debug-trace-loss")).show(ui.ctx(), |ui| {
                ui.set_max_width(380.0);
                theme::section(ui, "关闭当前调试记录？");
                ui.label("示例最近的事件尚未保存。继续会关闭当前记录并停止本机示例。");
                ui.horizontal(|ui| {
                    if theme::primary(ui, "保留记录").clicked() {
                        self.debugger.pending = None;
                    }
                    discard = ui.button("放弃并继续").clicked();
                });
            });
            if discard {
                if let Some(replacement) = self.debugger.pending.take() {
                    self.perform_debug_change(replacement);
                }
            } else if modal.should_close() {
                self.debugger.pending = None;
            }
        }
    }
}

impl Debugger {
    fn draw(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let local = self.target().is_some_and(|target| target.demo.is_some());
        let busy = self.busy();
        let linked = self.target().is_some_and(|target| {
            target.state.linked_buffer.is_some()
                && !target.state.stale()
                && target.state.phase != Phase::Finished
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if local {
                    if ui
                        .button("停止示例")
                        .on_hover_text("停止工作台内的示例线程，保留最终轨迹")
                        .clicked()
                    {
                        action = Some(Action::Stop);
                    }
                } else if theme::primary(ui, "启动调试示例").clicked() {
                    action = Some(Action::Replace(Replacement::StartDemo));
                }
                if ui.button("打开目标或轨迹…").clicked() {
                    action = Some(Action::Open);
                }
                if self.source.is_some() && ui.selectable_label(self.listing, "发布目录").clicked()
                {
                    self.listing = !self.listing;
                }
                if self.source.is_some() {
                    ui.separator();
                    if ui
                        .add_enabled(linked, Button::new("打开关联数据"))
                        .on_hover_text("切换到可扫描的数据端点，校验目标身份并遵守其写入范围")
                        .clicked()
                    {
                        action = Some(Action::Link);
                    }
                    let recorded = self.trace().is_some_and(|trace| !trace.events.is_empty());
                    if ui.add_enabled(recorded, Button::new("保存轨迹…")).clicked() {
                        action = Some(Action::Save);
                    }
                    if ui
                        .button("关闭记录")
                        .on_hover_text("关闭观察，不会停止外部程序。外部程序的暂停受主机超时保护。")
                        .clicked()
                    {
                        action = Some(Action::Replace(Replacement::Close));
                    }
                }
            });
            if busy {
                ui.spinner();
            }
            if self.unsaved() {
                ui.colored_label(theme::AMBER, "有未保存的事件");
            }
        });
        ui.separator();
        if self.source.is_none() || self.listing {
            return action.or_else(|| self.discovery(ui));
        }
        if let Some(error) = &self.poll_error {
            ui.colored_label(
                theme::ERROR,
                format!("已停止控制，正在尝试重新读取。{error}"),
            );
        }
        if let Some(control) = self.controls(ui) {
            action = Some(control);
        }
        ui.separator();
        let total = ui.available_size();
        let left = (total.x * 0.405).clamp(315.0, 535.0);
        let right = (total.x - left - ui.spacing().item_spacing.x).max(280.0);
        let layout = Layout::top_down(Align::Min);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(egui::vec2(left, total.y), layout, |ui| self.timeline(ui));
            ui.allocate_ui_with_layout(egui::vec2(right, total.y), layout, |ui| {
                if let Some(outcome) = self.details(ui) {
                    action = Some(outcome);
                }
            });
        });
        action
    }

    fn discovery(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let busy = self.busy();
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                theme::section(ui, "查找协作目标");
                ui.label(theme::muted(
                    "仅列出指定目录内已发布且心跳有效的 .cedbg 文件。",
                ));
            });
            ui.horizontal(|ui| {
                ui.label("发布目录");
                let response = ui.add(
                    TextEdit::singleline(&mut self.directory)
                        .desired_width((ui.available_width() - 118.0).max(80.0))
                        .char_limit(4096),
                );
                if response.changed() {
                    self.targets = None;
                }
                if ui.add_enabled(!busy, Button::new("列出目标")).clicked()
                    || !busy
                        && response.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    action = Some(Action::List);
                }
            });
            ui.separator();
            if let Some(list) = &self.targets {
                ui.label(theme::muted(format!(
                    "已找到 {} 个有效目标   跳过 {} 个非活动或无效端点{}",
                    list.targets.len(),
                    list.skipped,
                    if list.truncated {
                        "   已达目录读取上限"
                    } else {
                        ""
                    }
                )));
                ScrollArea::vertical()
                    .id_salt("published-debug-files")
                    .max_height((ui.available_height() - 150.0).max(115.0))
                    .show(ui, |ui| {
                        for target in &list.targets {
                            ui.horizontal(|ui| {
                                if ui.add_enabled(!busy, Button::new("连接")).clicked() {
                                    action = Some(Action::Replace(Replacement::Open(
                                        target.path.clone(),
                                    )));
                                }
                                ui.add_sized(
                                    [175.0, 22.0],
                                    Label::new(theme::heading(&target.name, 13.0)).truncate(),
                                )
                                .on_hover_text(&target.name);
                                ui.label(target.phase.to_string());
                                ui.label(if target.allow_control {
                                    "可控制"
                                } else {
                                    "只读"
                                });
                                ui.add(
                                    Label::new(theme::mono(target.path.display().to_string()))
                                        .truncate(),
                                )
                                .on_hover_text(target.path.display().to_string());
                            });
                        }
                    });
            } else {
                ui.label(theme::muted(
                    "尚未查询发布目录。也可以选择上方「打开目标或轨迹」直接连接。",
                ));
            }
        });
        ui.add_space(6.0);
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::section(ui, "第一次使用协作调试器");
            ui.label("1.  点击「启动调试示例」，示例会在 turn 检查点暂停。");
            ui.label(
                "2.  点击 health 所在行的「观察」，再点「继续」。生命值由 100 变为 73 时自动暂停。",
            );
            ui.label(
                "3.  查看调用栈或单步跳出。点「打开关联数据」可以扫描和修改示例主动开放的生命值。",
            );
            ui.separator();
            ui.label(theme::muted(
                "自有程序可用 Rust SDK 发布检查点。离线 .cetrace 轨迹只能回放，不连接外部目标。",
            ));
        });
        action
    }

    fn controls(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let busy = self.busy();
        let current = self.selected.is_none();
        let Some(source) = &self.source else {
            return None;
        };
        match source {
            Source::Replay { trace, path } => {
                ui.horizontal(|ui| {
                    theme::section(ui, "离线回放");
                    ui.add(Label::new(&trace.target).truncate());
                    if let Some(path) = path {
                        ui.add(Label::new(theme::muted(path.display().to_string())).truncate());
                    }
                });
            }
            Source::Target(target) => {
                let state = &target.state;
                let enabled = !busy
                    && self.poll_error.is_none()
                    && state.can_request()
                    && target.client.writable()
                    && current;
                let paused = enabled && state.phase == Phase::Paused;
                let can_leave = paused
                    && state
                        .latest()
                        .is_some_and(|event| event.point.frames.len() > 1);
                ui.horizontal_wrapped(|ui| {
                    let title = format!(
                        "{} · {}",
                        theme::preview(&state.trace.target, 16),
                        if state.stale() {
                            "心跳超时".to_owned()
                        } else {
                            state.phase.to_string()
                        }
                    );
                    ui.label(
                        theme::heading(title, 14.0).color(if paused || state.stale() {
                            theme::AMBER
                        } else {
                            theme::ACCENT
                        }),
                    )
                    .on_hover_text(target.path.display().to_string());
                    if !state.allow_control || !target.client.writable() {
                        ui.label(theme::muted("只读"));
                    }
                    ui.separator();
                    let commands = [
                        (
                            "暂停",
                            enabled && state.phase == Phase::Running,
                            DebugCommand::Pause,
                        ),
                        ("继续", paused, DebugCommand::Resume),
                        (
                            "步入",
                            paused,
                            DebugCommand::Step {
                                mode: StepMode::Into,
                            },
                        ),
                        (
                            "步过",
                            paused,
                            DebugCommand::Step {
                                mode: StepMode::Over,
                            },
                        ),
                        (
                            "跳出",
                            can_leave,
                            DebugCommand::Step {
                                mode: StepMode::Out,
                            },
                        ),
                    ];
                    for (title, enabled, command) in commands {
                        if ui.add_enabled(enabled, Button::new(title)).clicked() {
                            action = Some(Action::Control(command));
                        }
                    }
                    if let Some(delay) = state.interval_ms {
                        ui.separator();
                        ui.label("间隔");
                        ui.add_enabled(
                            enabled,
                            egui::DragValue::new(&mut self.interval)
                                .range(10..=5000)
                                .suffix(" ms"),
                        );
                        if ui
                            .add_enabled(enabled && self.interval != delay, Button::new("应用"))
                            .clicked()
                        {
                            action = Some(Action::Control(DebugCommand::Interval {
                                milliseconds: self.interval,
                            }));
                        }
                    }
                    if !current {
                        ui.colored_label(theme::AMBER, "正在查看历史，跟随最新后可控制");
                    } else if let Some(mode) = state.stepping {
                        ui.label(theme::muted(format!("等待{mode}")));
                    } else if paused {
                        ui.label(theme::muted(format!(
                            "暂停上限 {} s",
                            state.pause_timeout_ms as f64 / 1000.0
                        )))
                        .on_hover_text("到时自动恢复并清空断点，避免断开后目标一直暂停。");
                    }
                });
            }
        }
        action
    }

    fn timeline(&mut self, ui: &mut Ui) {
        theme::card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let index = self.chosen().unwrap_or(0);
            let Some(trace) = self.trace() else {
                return;
            };
            let count = trace.events.len();
            let truncated = trace.truncated();
            ui.horizontal_wrapped(|ui| {
                theme::section(ui, "调试事件");
                ui.label(theme::muted(format!(
                    "{} / {count}",
                    (index + 1).min(count)
                )));
                if truncated {
                    ui.colored_label(theme::AMBER, "仅保留最近一段");
                }
                if self.selected.is_some() {
                    ui.colored_label(theme::AMBER, "回放");
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(index > 0, Button::new("上一个")).clicked() {
                    self.choose(index - 1);
                }
                if ui
                    .add_enabled(index + 1 < count, Button::new("下一个"))
                    .clicked()
                {
                    self.choose(index + 1);
                }
                if ui
                    .add_enabled(
                        count > 1,
                        Button::new(if self.replay_at.is_some() {
                            "暂停回放"
                        } else {
                            "播放"
                        }),
                    )
                    .clicked()
                {
                    if self.replay_at.is_some() {
                        self.replay_at = None;
                    } else {
                        self.begin_replay();
                    }
                }
                if ui
                    .selectable_label(self.selected.is_none(), "跟随最新")
                    .clicked()
                {
                    self.replay_at = None;
                    self.selected = None;
                }
            });
            ui.separator();
            let mut clicked = None;
            let selected = self.chosen();
            let sequence = selected
                .and_then(|i| self.trace()?.events.get(i))
                .map(|event| event.sequence);
            let focus = self.focused_event != sequence;
            self.focused_event = sequence;
            let trace = self.trace().expect("trace active in this panel");
            let inner_height = (ui.available_height() - 32.0).max(64.0);
            ScrollArea::vertical()
                .id_salt("debug-history")
                .auto_shrink([false, false])
                .max_height(inner_height)
                .show(ui, |ui| {
                    for (i, event) in trace.events.iter().enumerate() {
                        let active = selected == Some(i);
                        // Keep the amount of text per row bounded even for imported traces.
                        let label = format!(
                            "#{:03}   {:>6} ms   {}    {}",
                            event.sequence, event.elapsed_ms, event.point.label, event.reason
                        );
                        let response = ui.add_sized(
                            [ui.available_width(), 23.0],
                            Button::selectable(active, theme::mono(&label)).truncate(),
                        );
                        if active && focus {
                            response.scroll_to_me(Some(Align::Center));
                        }
                        if response.clicked() {
                            clicked = Some(i);
                        }
                        response.on_hover_text(label);
                    }
                });
            if let Some(i) = clicked {
                self.choose(i);
            }
            let event = self
                .trace()
                .and_then(|trace| self.chosen().and_then(|i| trace.events.get(i)));
            if let Some(event) = event {
                ui.add(
                    Label::new(theme::muted(format!(
                        "事件 #{}    {}    +{} ms",
                        event.sequence, event.reason, event.elapsed_ms
                    )))
                    .truncate(),
                );
            }
        });
    }

    fn details(&mut self, ui: &mut Ui) -> Option<Action> {
        let mut action = None;
        let index = self.chosen();
        let controls = !self.busy() && self.poll_error.is_none();
        let Some(source) = &self.source else {
            return None;
        };
        let trace = source.trace();
        let state = match source {
            Source::Target(target) => Some(&target.state),
            _ => None,
        };
        let editable = controls
            && self.selected.is_none()
            && state.is_some_and(DebugState::can_request)
            && matches!(source, Source::Target(target) if target.client.writable());
        let Some(index) = index else {
            ui.label(theme::muted("等待目标发布首个源码检查点。"));
            return None;
        };
        let event = &trace.events[index];
        let previous = index.checked_sub(1).and_then(|i| trace.events.get(i));
        let mut frame_index = self
            .selected_frame
            .filter(|(seq, _)| *seq == event.sequence)
            .map_or(0, |(_, index)| index)
            .min(event.point.frames.len() - 1);
        let max_height = ui.available_height();
        ScrollArea::vertical()
            .id_salt("debug-details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                theme::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::heading(&event.point.label, 15.0).color(theme::ACCENT));
                        ui.label(theme::muted(format!(
                            "#{}   {}   +{} ms",
                            event.sequence, event.reason, event.elapsed_ms
                        )));
                    });
                    ui.separator();
                    ui.columns(2, |columns| {
                        self::variables(&mut columns[0], event, previous, editable, &mut action);
                        self::stack(&mut columns[1], event, &mut frame_index);
                    });
                });
                self.selected_frame = Some((event.sequence, frame_index));
                let frame = &event.point.frames[frame_index];
                let view = source::SourceView {
                    frame,
                    trace,
                    state,
                    enabled: editable,
                };
                let statement = if frame_index == 0 {
                    &event.point.statement
                } else {
                    ""
                };
                let show_source = |ui: &mut Ui| view.show(ui, statement);
                let command = if max_height < 480. && frame_index == 0 {
                    egui::CollapsingHeader::new(format!(
                        "源码   {}:{}",
                        theme::preview(&frame.file, 32),
                        frame.line
                    ))
                    .id_salt("show-debug-source")
                    .show(ui, show_source)
                    .body_returned
                    .flatten()
                } else {
                    show_source(ui)
                };
                if let Some(command) = command {
                    action = Some(Action::Control(command));
                }
                if let Some(state) = state {
                    theme::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(request) = self.rules.ui(ui, state, editable) {
                            action = Some(request);
                        }
                    });
                    if max_height > 455.0
                        && matches!(source, Source::Target(target) if target.demo.is_some())
                    {
                        ui.label(theme::muted(training_hint(&event.point.label)));
                    }
                } else {
                    ui.label(theme::muted(
                        "显示目标在每个事件中发布的数据。回放不会启动程序或执行源代码。",
                    ));
                }
            });
        action
    }
}

fn variables(
    ui: &mut Ui,
    event: &TraceEvent,
    previous: Option<&TraceEvent>,
    enabled: bool,
    action: &mut Option<Action>,
) {
    theme::section(ui, "已发布变量");
    if event.point.variables.is_empty() {
        ui.label(theme::muted("未发布变量"));
    }
    ScrollArea::vertical()
        .id_salt("debug-vars")
        .max_height(116.0)
        .show(ui, |ui| {
            for variable in &event.point.variables {
                let older = previous.and_then(|e| e.point.get(&variable.name));
                let changed = older.is_some_and(|v| v != &variable.value);
                let title = match older {
                    Some(before) if changed => {
                        format!("{} = {before} → {}", variable.name, variable.value)
                    }
                    _ => format!("{} = {}", variable.name, variable.value),
                };
                let detail = if let Some(before) = older {
                    format!(
                        "{}   {}\n当前值  {}\n上一事件  {}",
                        variable.name,
                        variable.value.type_name(),
                        variable.value,
                        before
                    )
                } else {
                    format!(
                        "{}   {}\n当前值  {}",
                        variable.name,
                        variable.value.type_name(),
                        variable.value
                    )
                };
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - if enabled { 51.0 } else { 0.0 }).max(45.0);
                    let text = RichText::new(title).monospace().color(if changed {
                        theme::AMBER
                    } else {
                        theme::INK
                    });
                    ui.add_sized([width, 23.0], Label::new(text).truncate().selectable(true))
                        .on_hover_text(detail);
                    if enabled && ui.button("观察").clicked() {
                        *action = Some(Action::Control(DebugCommand::Add {
                            breakpoint: Breakpoint {
                                trigger: Trigger::Change {
                                    variable: variable.name.clone(),
                                },
                                condition: None,
                            },
                        }));
                    }
                });
            }
        });
}

fn stack(ui: &mut Ui, event: &TraceEvent, frame_index: &mut usize) {
    theme::section(ui, "调用栈").on_hover_text("选择栈帧查看目标发布的源码片段");
    ScrollArea::vertical()
        .id_salt("debug-stack")
        .max_height(116.0)
        .show(ui, |ui| {
            for (i, frame) in event.point.frames.iter().enumerate() {
                let line = format!("[{i}] {}    {}:{}", frame.function, frame.file, frame.line);
                let selected = *frame_index == i;
                let label =
                    theme::mono(&line).color(if selected { theme::ACCENT } else { theme::INK });
                let row = ui
                    .add_sized(
                        Vec2::new(ui.available_width(), 23.0),
                        Button::selectable(selected, label).truncate(),
                    )
                    .on_hover_text(line);
                if row.clicked() {
                    *frame_index = i;
                }
            }
        });
}

fn training_hint(label: &str) -> &'static str {
    match label {
        "turn" => "给 health 添加观察点，再点「继续」，目标会在值变化时暂停。",
        "damage" => "现在在 take_hit 内。步入可以观察本轮的生命值更新。",
        "applied" => "选择调用栈中的 run 可查看调用位置。「跳出」可在上层函数暂停。",
        _ => "选中左侧任一历史事件可查看当时的变量和调用栈。",
    }
}
