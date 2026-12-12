use super::{
    endpoint::{Publisher, Request},
    invalid, json_write,
    model::*,
};
use crate::{LiveHost, Result};
use std::{
    collections::VecDeque,
    path::Path,
    time::{Duration, Instant},
};

const HEARTBEAT: Duration = Duration::from_millis(500);

/// Explicit, local publisher policy. A read-only target accepts no controls,
/// regardless of whether the client has write permissions on its endpoint file.
#[derive(Clone, Debug)]
pub struct HostOptions {
    pub name: String,
    pub allow_control: bool,
    pub pause_on_entry: bool,
    pub pause_timeout_ms: u64,
    /// The demo and wait_at honor this pace; None disables interval controls.
    pub interval_ms: Option<u64>,
}

impl HostOptions {
    pub fn validate(&self) -> Result<()> {
        validate_text(&self.name, 160)?;
        if self.pause_on_entry && !self.allow_control {
            return Err(invalid("只读观察模式不可在入口暂停"));
        }
        if !(100..=3_600_000).contains(&self.pause_timeout_ms) {
            return Err(invalid("暂停上限应在 100 至 3600000 毫秒之间"));
        }
        if self
            .interval_ms
            .is_some_and(|delay| !(10..=5000).contains(&delay))
        {
            return Err(invalid("检查点间隔应在 10 至 5000 毫秒之间"));
        }
        Ok(())
    }

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            allow_control: true,
            pause_on_entry: false,
            pause_timeout_ms: 120_000,
            interval_ms: None,
        }
    }
}

/// A publisher only observes source locations and typed values the owner passes in.
/// One producer owns the state machine, including the active breakpoint list.
pub struct DebugHost {
    endpoint: Publisher,
    state: DebugState,
    machine: Machine,
    last_heartbeat: Instant,
}

struct Machine {
    started: Instant,
    paused_at: Option<Instant>,
    pause_on_entry: bool,
    step_depth: usize,
    last_rule: u64,
    sizes: VecDeque<usize>,
    history_bytes: usize,
}

impl DebugHost {
    /// Create a new endpoint. Existing paths are never replaced. The optional
    /// linked data endpoint must be published separately at linked_buffer_path(path).
    pub fn publish(path: &Path, options: HostOptions, live: Option<&LiveHost>) -> Result<Self> {
        options.validate()?;
        let state = DebugState {
            phase: Phase::Running,
            control_revision: 1,
            heartbeat_ms: super::now_ms(),
            allow_control: options.allow_control,
            pause_timeout_ms: options.pause_timeout_ms,
            interval_ms: options.interval_ms,
            linked_buffer: live.map(LiveHost::endpoint_id),
            stepping: None,
            rules: vec![],
            receipts: VecDeque::new(),
            trace: Trace {
                target: options.name,
                events: VecDeque::new(),
            },
        };
        state.validate()?;
        let endpoint = Publisher::create(path, &state)?;
        Ok(Self {
            endpoint,
            state,
            machine: Machine {
                started: Instant::now(),
                pause_on_entry: options.pause_on_entry,
                paused_at: None,
                step_depth: 0,
                last_rule: 0,
                sizes: VecDeque::new(),
                history_bytes: 0,
            },
            last_heartbeat: Instant::now(),
        })
    }

    pub fn state(&self) -> &DebugState {
        &self.state
    }

    /// Publish a new checkpoint before entering the corresponding source operation.
    /// A paused target must poll until resumed before advancing to the next checkpoint.
    pub fn checkpoint(&mut self, point: Checkpoint) -> Result<Phase> {
        if self.state.phase != Phase::Running {
            return Err(invalid("只有运行中的目标才能进入新检查点"));
        }
        point.validate()?;
        let reason = self.machine.reason(&self.state, &point);
        self.machine.record(&mut self.state, point, reason)?;
        self.machine.pause_on_entry = false;
        if reason != Reason::Checkpoint {
            self.machine.pause(&mut self.state)?;
            advance_revision(&mut self.state)?;
        }
        self.flush()
    }

    /// Refresh a paused frame after the program has verified and applied a data edit.
    /// No step is consumed and no source location can be changed by this operation.
    pub fn refresh_variables(&mut self, variables: Vec<Variable>) -> Result<()> {
        if self.state.phase != Phase::Paused {
            return Err(invalid("仅暂停时允许刷新当前栈帧"));
        }
        let mut point = self.latest_point()?;
        point.variables = variables;
        point.validate()?;
        if self
            .state
            .latest()
            .is_some_and(|event| event.point == point)
        {
            return Ok(());
        }
        self.machine
            .record(&mut self.state, point, Reason::Updated)?;
        self.flush()?;
        Ok(())
    }

    /// Process at most one control request and publish a heartbeat as needed.
    /// Call regularly while waiting on a paused checkpoint. A pause timeout also
    /// disarms all rules, so a disconnected client cannot trap a program forever.
    pub fn poll(&mut self) -> Result<Phase> {
        if self.state.phase == Phase::Finished {
            return Ok(Phase::Finished);
        }
        let expired = self.machine.paused_at.is_some_and(|since| {
            since.elapsed() >= Duration::from_millis(self.state.pause_timeout_ms)
        });
        if expired {
            let point = self.latest_point()?;
            self.machine
                .record(&mut self.state, point, Reason::Timeout)?;
            self.machine.resume(&mut self.state, None)?;
            self.state.rules.clear();
            advance_revision(&mut self.state)?;
        }
        let heartbeat = expired || self.last_heartbeat.elapsed() >= HEARTBEAT;
        let prior = self.state.heartbeat_ms;
        self.endpoint
            .poll(&mut self.state, heartbeat, |state, request| {
                self.machine.apply(state, request)
            })?;
        if self.state.heartbeat_ms != prior || heartbeat {
            self.last_heartbeat = Instant::now();
        }
        Ok(self.state.phase)
    }

    /// Blocking convenience for a program with no other work to do at a checkpoint.
    /// The application thread resumes on an explicit request or bounded pause timeout.
    pub fn wait_at(&mut self, point: Checkpoint) -> Result<()> {
        self.checkpoint(point)?;
        let start = Instant::now();
        loop {
            let phase = self.poll()?;
            if phase != Phase::Paused
                && start.elapsed() >= Duration::from_millis(self.state.interval_ms.unwrap_or(0))
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    /// Mark the last trace as finished and reject further commands.
    /// The owner can archive the final read-only recording later.
    pub fn finish(&mut self) -> Result<()> {
        if self.state.phase != Phase::Finished {
            advance_revision(&mut self.state)?;
            self.state.phase = Phase::Finished;
            self.machine.paused_at = None;
            self.state.stepping = None;
        }
        self.flush().map(|_| ())
    }

    fn flush(&mut self) -> Result<Phase> {
        self.endpoint.flush(&mut self.state)?;
        self.last_heartbeat = Instant::now();
        Ok(self.state.phase)
    }

    fn latest_point(&self) -> Result<Checkpoint> {
        self.state
            .latest()
            .map(|event| event.point.clone())
            .ok_or_else(|| invalid("尚未发布首个检查点"))
    }
}

impl Drop for DebugHost {
    fn drop(&mut self) {
        if self.state.phase != Phase::Finished {
            let _ = self.finish();
        }
    }
}

fn advance_revision(state: &mut DebugState) -> Result<()> {
    state.control_revision = state
        .control_revision
        .checked_add(1)
        .ok_or_else(|| invalid("控制版本号已耗尽"))?;
    Ok(())
}

impl Machine {
    fn reason(&self, state: &DebugState, point: &Checkpoint) -> Reason {
        if self.pause_on_entry {
            return Reason::Entry;
        }
        if let Some(rule) = state.rules.iter().find(|rule| {
            rule.breakpoint
                .matches(state.latest().map(|event| &event.point), point)
        }) {
            return Reason::Breakpoint { id: rule.id };
        }
        if let Some(mode) = state.stepping {
            let depth = point.frames.len();
            if match mode {
                StepMode::Into => true,
                StepMode::Over => depth <= self.step_depth,
                StepMode::Out => depth < self.step_depth,
            } {
                return Reason::Step { mode };
            }
        }
        Reason::Checkpoint
    }

    fn record(&mut self, state: &mut DebugState, point: Checkpoint, reason: Reason) -> Result<()> {
        let sequence = state
            .latest()
            .map_or(0, |event| event.sequence)
            .checked_add(1)
            .ok_or_else(|| invalid("调试事件序号已耗尽"))?;
        let event = TraceEvent {
            sequence,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            reason,
            point,
        };
        let size = json_write(&event)?.len();
        // Reserve room for a different reason when the current event is repeated
        // by a manual pause, an approved update or a timeout.
        if size > MAX_EVENT_BYTES || json_write(&event.point)?.len() > MAX_EVENT_BYTES - 256 {
            return Err(invalid("单个调试检查点的编码数据超出上限"));
        }
        while state.trace.events.len() >= MAX_EVENTS
            || self.history_bytes + size > MAX_HISTORY_BYTES
        {
            self.history_bytes -= self
                .sizes
                .pop_front()
                .expect("event sizes track the history");
            state.trace.events.pop_front();
        }
        self.history_bytes += size;
        self.sizes.push_back(size);
        state.trace.events.push_back(event);
        Ok(())
    }

    fn pause(&mut self, state: &mut DebugState) -> Result<()> {
        if state.phase != Phase::Running || state.latest().is_none() {
            return Err(invalid("目标尚未到达检查点或已暂停"));
        }
        self.paused_at = Some(Instant::now());
        state.phase = Phase::Paused;
        state.stepping = None;
        Ok(())
    }

    fn resume(&mut self, state: &mut DebugState, step: Option<StepMode>) -> Result<()> {
        if state.phase != Phase::Paused {
            return Err(invalid("请先暂停目标"));
        }
        let depth = state
            .latest()
            .ok_or_else(|| invalid("目标没有当前栈帧"))?
            .point
            .frames
            .len();
        if step == Some(StepMode::Out) && depth < 2 {
            return Err(invalid("当前为最外层栈帧，不能跳出"));
        }
        self.step_depth = depth;
        self.paused_at = None;
        state.phase = Phase::Running;
        state.stepping = step;
        Ok(())
    }

    fn apply(&mut self, state: &mut DebugState, request: Request) -> Result<()> {
        if !state.allow_control || state.phase == Phase::Finished {
            return Err(invalid("目标只允许观察或已结束"));
        }
        let now = super::now_ms();
        if request.expires_ms <= now || request.expires_ms - now > STALE_AFTER_MS {
            return Err(invalid("控制请求已超时，请刷新后重试"));
        }
        if state.control_revision != request.revision {
            return Err(invalid("控制状态已变化，请刷新后重试"));
        }
        match request.command {
            DebugCommand::Pause => {
                self.pause(state)?;
                let point = state
                    .latest()
                    .expect("pause verifies a current frame")
                    .point
                    .clone();
                self.record(state, point, Reason::Paused)?;
            }
            DebugCommand::Resume => self.resume(state, None)?,
            DebugCommand::Step { mode } => self.resume(state, Some(mode))?,
            DebugCommand::Add { breakpoint } => {
                breakpoint.validate()?;
                if state.rules.len() >= MAX_BREAKPOINTS {
                    return Err(invalid("断点最多为 64 个"));
                }
                if state.rules.iter().any(|rule| rule.breakpoint == breakpoint) {
                    return Err(invalid("该断点已经存在"));
                }
                self.last_rule = self
                    .last_rule
                    .checked_add(1)
                    .ok_or_else(|| invalid("断点编号已耗尽"))?;
                state.rules.push(Rule {
                    id: self.last_rule,
                    breakpoint,
                });
            }
            DebugCommand::Remove { id } => {
                let index = state
                    .rules
                    .iter()
                    .position(|rule| rule.id == id)
                    .ok_or_else(|| invalid("未找到该断点"))?;
                state.rules.remove(index);
            }
            DebugCommand::Clear => state.rules.clear(),
            DebugCommand::Interval { milliseconds } => {
                if state.interval_ms.is_none() {
                    return Err(invalid("目标未开放检查点间隔调节"));
                }
                if !(10..=5000).contains(&milliseconds) {
                    return Err(invalid("检查点间隔必须在 10 至 5000 毫秒之间"));
                }
                state.interval_ms = Some(milliseconds);
            }
        }
        advance_revision(state)
    }
}
