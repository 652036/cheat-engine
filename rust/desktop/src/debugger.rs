//! The debugging workspace has a separate lifetime from the data editor. Switching
//! snapshots must not resume a host, delete a recording, or select an unrelated file.

mod ui;

use crate::{FileTask, Studio, Tab, egui, invalid};
use ce_core::{
    Error, Result,
    debugger::{
        DebugClient, DebugCommand, DebugState, LocalDemo, Phase, TargetList, Trace, TraceEvent,
        linked_buffer_path, list_targets,
    },
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_millis(180);

struct LiveTarget {
    client: DebugClient,
    path: PathBuf,
    recording: Option<PathBuf>,
    state: DebugState,
    /// Owns the background example and its private temporary files, if any.
    demo: Option<LocalDemo>,
}

impl LiveTarget {
    fn read(path: PathBuf, demo: Option<LocalDemo>) -> Result<Self> {
        let client = DebugClient::connect(&path)?;
        let state = client.read()?;
        Ok(Self {
            client,
            path,
            recording: None,
            state,
            demo,
        })
    }
}

enum Source {
    Target(Box<LiveTarget>),
    Replay { trace: Trace, path: Option<PathBuf> },
}

impl Source {
    fn load(path: PathBuf) -> Result<Self> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cetrace"))
        {
            Ok(Self::Replay {
                trace: Trace::load(&path)?,
                path: Some(path),
            })
        } else {
            Ok(Self::Target(Box::new(LiveTarget::read(path, None)?)))
        }
    }

    fn launch() -> Result<Self> {
        let demo = LocalDemo::start()?;
        Ok(Self::Target(Box::new(LiveTarget::read(
            demo.path().to_owned(),
            Some(demo),
        )?)))
    }

    fn trace(&self) -> &Trace {
        match self {
            Self::Target(target) => &target.state.trace,
            Self::Replay { trace, .. } => trace,
        }
    }
}

enum Outcome {
    Opened(Source),
    State(Box<DebugState>),
    Targets(TargetList),
    Saved(PathBuf, u64),
    Confirm(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Open,
    Poll,
    Control,
    List,
    Save,
}

struct Job {
    kind: Work,
    receiver: Receiver<Result<Outcome>>,
}

#[derive(Clone)]
enum Replacement {
    Open(PathBuf),
    StartDemo,
    Close,
}

#[derive(Default)]
pub(crate) struct Debugger {
    source: Option<Source>,
    job: Option<Job>,
    next_poll: Option<Instant>,
    /// None tracks the latest event. An explicit sequence remains stable as the ring shifts.
    selected: Option<u64>,
    focused_event: Option<u64>,
    selected_frame: Option<(u64, usize)>,
    replay_at: Option<Instant>,
    saved_through: u64,
    /// Only a desktop-owned, ephemeral recording needs a discard confirmation.
    ephemeral: bool,
    pending: Option<Replacement>,
    directory: String,
    targets: Option<TargetList>,
    listing: bool,
    rules: ui::RuleForm,
    interval: u64,
    poll_error: Option<String>,
}

impl Debugger {
    fn trace(&self) -> Option<&Trace> {
        self.source.as_ref().map(Source::trace)
    }

    fn target(&self) -> Option<&LiveTarget> {
        match self.source.as_ref()? {
            Source::Target(target) => Some(target),
            Source::Replay { .. } => None,
        }
    }

    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.kind != Work::Poll)
    }

    fn unsaved(&self) -> bool {
        self.ephemeral
            && self
                .trace()
                .and_then(|trace| trace.events.back())
                .is_some_and(|event| event.sequence > self.saved_through)
    }

    fn chosen(&self) -> Option<usize> {
        let trace = self.trace()?;
        let last = trace.events.len().checked_sub(1)?;
        match self.selected {
            None => Some(last),
            Some(sequence) => Some(
                sequence
                    .saturating_sub(trace.events[0].sequence)
                    .min(last as u64) as usize,
            ),
        }
    }

    fn choose(&mut self, index: usize) {
        self.selected = self
            .trace()
            .and_then(|trace| trace.events.get(index))
            .map(|event| event.sequence);
        self.replay_at = None;
    }

    fn run(
        &mut self,
        kind: Work,
        task: impl FnOnce() -> Result<Outcome> + Send + 'static,
    ) -> Result<()> {
        if self.busy() {
            return Err(invalid("请等待当前调试操作完成。"));
        }
        let (sender, receiver) = channel();
        thread::Builder::new()
            .name("ce-debug-client".into())
            .spawn(move || {
                let _ = sender.send(task());
            })?;
        // A passive read can be superseded. Its private receiver will be discarded.
        self.job = Some(Job { kind, receiver });
        Ok(())
    }

    fn tick_playback(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.replay_at {
            if Instant::now() >= next {
                let index = self.chosen().unwrap_or(0);
                let count = self.trace().map_or(0, |trace| trace.events.len());
                self.replay_at = None;
                if index + 1 < count {
                    self.choose(index + 1);
                    if index + 2 < count {
                        self.schedule_next();
                    }
                }
            }
            if let Some(next) = self.replay_at {
                ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
            }
        }
    }

    fn schedule_next(&mut self) {
        if let (Some(index), Some(trace)) = (self.chosen(), self.trace())
            && let Some(next) = trace.events.get(index + 1)
        {
            let delta = next
                .elapsed_ms
                .saturating_sub(trace.events[index].elapsed_ms);
            self.replay_at = Some(Instant::now() + Duration::from_millis(delta.clamp(80, 2_000)));
        }
    }

    fn begin_replay(&mut self) {
        let count = self.trace().map_or(0, |trace| trace.events.len());
        if count < 2 {
            return;
        }
        if self.chosen().is_none_or(|index| index + 1 >= count) {
            self.choose(0);
        }
        self.schedule_next();
    }

    fn ready(&mut self) -> Option<(Work, Result<Outcome>)> {
        let job = self.job.as_ref()?;
        let outcome = match job.receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(invalid("调试工作线程已退出。")),
        };
        let kind = job.kind;
        self.job = None;
        Some((kind, outcome))
    }
}

impl Studio {
    pub(crate) fn debug_endpoint_paths(&self) -> Option<(&Path, PathBuf)> {
        let target = self.debugger.target()?;
        Some((&target.path, linked_buffer_path(&target.path)))
    }

    pub(crate) fn trace_source_path(&self) -> Option<&Path> {
        match self.debugger.source.as_ref()? {
            Source::Target(target) => target.recording.as_deref(),
            Source::Replay { path, .. } => path.as_deref(),
        }
    }

    pub(crate) fn has_unsaved_debugger(&self) -> bool {
        self.debugger.unsaved()
            || self
                .debugger
                .job
                .as_ref()
                .is_some_and(|job| matches!(job.kind, Work::Control | Work::Save))
    }

    pub(crate) fn has_debugger_modal(&self) -> bool {
        self.debugger.pending.is_some()
    }

    pub(crate) fn debugger_target_changed(&mut self) {
        // The data editor is independent. Only refresh the debugging view, so
        // a new or detached sidecar never acquires debugger controls.
        self.debugger.next_poll = None;
    }

    pub(crate) fn open_debugger(&mut self, path: PathBuf) {
        self.tab = Tab::Debug;
        self.request_debug_change(Replacement::Open(path));
    }

    fn request_debug_change(&mut self, replacement: Replacement) {
        if self.debugger.busy() {
            self.error("请先等待当前调试操作完成。");
        } else if self.debugger.unsaved() {
            self.debugger.pending = Some(replacement);
        } else {
            self.perform_debug_change(replacement);
        }
    }

    fn sidecar_selected(&self) -> bool {
        self.debugger.target().is_some_and(|target| {
            self.live
                .as_ref()
                .is_some_and(|live| live.name() == linked_buffer_path(&target.path))
        })
    }

    fn perform_debug_change(&mut self, replacement: Replacement) {
        if self.sidecar_selected() && self.live.as_ref().is_some_and(|live| live.pending()) {
            self.error("请先等待关联数据的修改回执。");
            return;
        }
        let result = match replacement {
            Replacement::Open(path) => self
                .debugger
                .run(Work::Open, move || Source::load(path).map(Outcome::Opened)),
            Replacement::StartDemo => self
                .debugger
                .run(Work::Open, || Source::launch().map(Outcome::Opened)),
            Replacement::Close => {
                if self.sidecar_selected() {
                    self.disconnect_live();
                }
                self.debugger = Debugger::default();
                self.notice("已关闭调试视图，外部目标运行状态不变。");
                return;
            }
        };
        match result {
            Err(error) => self.error(error),
            Ok(()) => self.notice("正在打开调试数据…"),
        }
    }

    fn stop_debug_demo(&mut self) {
        if self.debugger.busy()
            || !self
                .debugger
                .target()
                .is_some_and(|target| target.demo.is_some())
        {
            return;
        }
        if self.sidecar_selected() {
            if self.live.as_ref().is_some_and(|live| live.pending()) {
                self.error("请先等待关联数据的修改回执。");
                return;
            }
            self.disconnect_live();
        }
        self.debugger.job = None;
        let Some(Source::Target(mut target)) = self.debugger.source.take() else {
            return;
        };
        let demo = target.demo.take().expect("local example verified above");
        let trace = target.state.trace;
        drop(target.client);
        self.debugger.poll_error = None;
        self.debugger.replay_at = None;
        let trace = match demo.finish_recording() {
            Ok(final_trace) => {
                self.notice("示例已停止，保留最终轨迹供回放或另存。");
                final_trace
            }
            Err(error) => {
                self.error(format!("无法取得最终状态，保留最后读取的轨迹。{error}"));
                trace
            }
        };
        self.debugger.source = Some(Source::Replay {
            trace,
            path: target.recording,
        });
    }

    fn discover_debug_targets(&mut self) {
        let path = PathBuf::from(&self.debugger.directory);
        if path.as_os_str().is_empty() {
            self.error("请选择发布目录。");
            return;
        }
        self.debugger.targets = None;
        if let Err(error) = self.debugger.run(Work::List, move || {
            list_targets(&path).map(Outcome::Targets)
        }) {
            self.error(error);
        }
    }

    fn send_debug_command(&mut self, command: DebugCommand) {
        let Some(target) = self.debugger.target() else {
            return;
        };
        let client = target.client.clone();
        let revision = target.state.control_revision;
        self.debugger.selected = None;
        self.debugger.replay_at = None;
        if let Err(error) = self.debugger.run(Work::Control, move || {
            client
                .command(revision, command, Duration::from_secs(3))
                .map(Box::new)
                .map(Outcome::State)
        }) {
            self.error(error);
        }
    }

    pub(crate) fn save_debug_trace(&mut self, path: PathBuf, overwrite: bool) {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cetrace"))
        {
            self.error("请把调试轨迹保存为 .cetrace 文件。");
            return;
        }
        let Some(trace) = self.debugger.trace().cloned() else {
            self.error("没有可保存的调试记录。");
            return;
        };
        if let Err(error) = self.debugger.run(Work::Save, move || {
            let through = trace.events.back().map_or(0, |event| event.sequence);
            match trace.save(&path, overwrite) {
                Ok(()) => Ok(Outcome::Saved(path, through)),
                Err(Error::Io(error))
                    if !overwrite && error.kind() == io::ErrorKind::AlreadyExists =>
                {
                    Ok(Outcome::Confirm(path))
                }
                Err(error) => Err(error),
            }
        }) {
            self.error(error);
        }
    }

    fn finish_debug_work(&mut self, kind: Work, result: Result<Outcome>) {
        self.debugger.next_poll = Some(Instant::now() + REFRESH);
        match result {
            Err(error) => {
                if kind == Work::Poll {
                    self.debugger.poll_error = Some(error.to_string());
                    self.debugger.next_poll = Some(Instant::now() + Duration::from_secs(2));
                } else {
                    self.error(error);
                }
            }
            Ok(Outcome::Opened(source)) => {
                if self.sidecar_selected() {
                    if self.live.as_ref().is_some_and(|live| live.pending()) {
                        self.error("请先等待关联数据的修改回执。");
                        return;
                    }
                    self.disconnect_live();
                }
                let mut debugger = Debugger::default();
                match &source {
                    Source::Target(target) => {
                        debugger.ephemeral = target.demo.is_some();
                        debugger.interval = target.state.interval_ms.unwrap_or(400);
                        self.notice(if debugger.ephemeral {
                            "调试示例已启动。单步进入函数，再单步观察 health 变化。"
                        } else {
                            "已打开目标主动发布的调试数据。"
                        });
                    }
                    Source::Replay {
                        path: Some(path), ..
                    } => {
                        self.remember_file(FileTask::OpenDebug, path, 0);
                        debugger.selected =
                            source.trace().events.front().map(|event| event.sequence);
                        self.notice("已载入离线轨迹，不连接目标。");
                    }
                    _ => {}
                }
                debugger.source = Some(source);
                self.debugger = debugger;
                self.tab = Tab::Debug;
            }
            Ok(Outcome::Targets(targets)) => {
                self.debugger.targets = Some(targets);
            }
            Ok(Outcome::Saved(path, sequence)) => {
                self.debugger.saved_through = sequence;
                match self.debugger.source.as_mut() {
                    Some(Source::Target(target)) => target.recording = Some(path.clone()),
                    Some(Source::Replay { path: name, .. }) => *name = Some(path.clone()),
                    None => {}
                }
                self.remember_file(FileTask::SaveTrace, &path, 0);
                self.notice(format!("已保存调试轨迹至事件 #{sequence}。"));
            }
            Ok(Outcome::Confirm(path)) => self.confirm_overwrite(FileTask::SaveTrace, path),
            Ok(Outcome::State(state)) => {
                self.debugger.poll_error = None;
                if let Some(Source::Target(target)) = self.debugger.source.as_mut() {
                    if state.interval_ms != target.state.interval_ms
                        && let Some(interval) = state.interval_ms
                    {
                        self.debugger.interval = interval;
                    }
                    target.state = *state;
                    if self
                        .debugger
                        .selected
                        .zip(target.state.trace.events.front())
                        .is_some_and(|(selected, first)| selected < first.sequence)
                    {
                        self.debugger.selected = None;
                        self.debugger.replay_at = None;
                        self.notice("所选事件已移出历史记录，已跟随最新事件。");
                    } else if kind == Work::Control {
                        self.notice("目标已确认调试命令。");
                    }
                }
            }
        }
    }

    pub(crate) fn poll_debugger(&mut self, ctx: &egui::Context) {
        if let Some((kind, result)) = self.debugger.ready() {
            self.finish_debug_work(kind, result);
        }
        if self.debugger.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(20));
            return;
        }
        if self.tab != Tab::Debug {
            return;
        }
        self.debugger.tick_playback(ctx);
        if self.debugger.pending.is_some() || self.modal_open() {
            return;
        }
        let Some(target) = self.debugger.target() else {
            return;
        };
        if target.state.phase == Phase::Finished {
            return;
        }
        if let Some(next) = self.debugger.next_poll
            && Instant::now() < next
        {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
            return;
        }
        let client = target.client.clone();
        if let Err(error) = self.debugger.run(Work::Poll, move || {
            client.read().map(Box::new).map(Outcome::State)
        }) {
            self.error(error);
        }
        ctx.request_repaint_after(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests;
