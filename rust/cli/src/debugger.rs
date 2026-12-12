//! Commands for actively published source-level checkpoints and offline recordings.

use crate::{Output, terminal_field};
use anyhow::{Context, Result, bail, ensure};
use ce_core::debugger::{
    Breakpoint, Condition, DebugClient, DebugCommand as Control, DebugState, DemoTarget, Phase,
    StepMode, Trace, TraceEvent, Trigger, linked_buffer_path, list_targets,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use std::{
    fmt::Write,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[derive(Subcommand)]
pub enum DebugCommand {
    /// 发布一个本机练习程序，首次检查点默认暂停
    Demo {
        /// 新建 .cedbg 文件，另建同名附加 .ce-debug 的数据文件
        endpoint: PathBuf,
        /// 首次检查点直接运行
        #[arg(long)]
        running: bool,
        /// 只读观察，禁止控制命令和数据写入
        #[arg(long)]
        observe_only: bool,
        /// 调试检查点的运行间隔
        #[arg(long, default_value_t = 400, value_parser = clap::value_parser!(u64).range(10..=5000))]
        interval_ms: u64,
        /// 自动清除断点并恢复运行前的最长暂停时间
        #[arg(long, default_value_t = 120000, value_parser = clap::value_parser!(u64).range(100..=3600000))]
        pause_timeout_ms: u64,
        /// 自动停止前的运行毫秒数（包括暂停时间）
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        duration_ms: Option<u64>,
    },
    /// 只在指定目录中列出主动发布的 .cedbg 文件
    List { directory: PathBuf },
    /// 当前栈帧、变量和断点
    Status { endpoint: PathBuf },
    /// 等待指定状态，可选要求事件序号大于某值
    Wait {
        endpoint: PathBuf,
        #[arg(long, value_enum, default_value = "paused")]
        phase: WaitPhase,
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 5000, value_parser = clap::value_parser!(u64).range(1..=60_000))]
        timeout_ms: u64,
    },
    /// 在目标主动轮询的检查点暂停
    Pause(Controller),
    /// 恢复运行，断点仍生效
    Resume(Controller),
    /// 进入、跳过或跳出当前栈帧，默认等待下一次停止
    Step {
        #[command(flatten)]
        controller: Controller,
        #[arg(value_enum, default_value = "into")]
        mode: Step,
        /// 不等待下一次停止，仍等待命令确认
        #[arg(long)]
        no_wait: bool,
    },
    /// 按检查点名称或文件名与行号设置断点
    Break {
        #[command(flatten)]
        controller: Controller,
        #[arg(long, required_unless_present = "file", conflicts_with_all = ["file", "line"])]
        label: Option<String>,
        #[arg(long, requires = "line")]
        file: Option<String>,
        #[arg(long, requires = "file", value_parser = clap::value_parser!(u32).range(1..))]
        line: Option<u32>,
        /// 可选条件，例如 "health <= 73"
        #[arg(long)]
        condition: Option<Condition>,
    },
    /// 变量相对上一个检查点变化时暂停
    Watch {
        #[command(flatten)]
        controller: Controller,
        variable: String,
        #[arg(long)]
        condition: Option<Condition>,
    },
    /// 按编号移除一个断点或观察点
    Remove {
        #[command(flatten)]
        controller: Controller,
        id: u64,
    },
    /// 清空所有断点及观察点
    Clear(Controller),
    /// 仅当目标主动允许时，调整检查点间隔（毫秒）
    Interval {
        #[command(flatten)]
        controller: Controller,
        #[arg(value_parser = clap::value_parser!(u64).range(10..=5000))]
        milliseconds: u64,
    },
    /// 读取事件历史，或另存为只读的 .cetrace 记录
    Trace {
        endpoint: PathBuf,
        /// 保存为一个新的 .cetrace 文件
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 回放保存的 .cetrace 文件（不连接目标）
    Replay {
        input: PathBuf,
        /// 只显示指定事件序号
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        event: Option<u64>,
    },
}

#[derive(Args)]
pub struct Controller {
    endpoint: PathBuf,
    /// 要求目标仍处于给定控制版本，否则拒绝
    #[arg(long)]
    revision: Option<u64>,
    /// 等待目标回执和可选单步停止的毫秒数
    #[arg(long, default_value_t = 12_000, value_parser = clap::value_parser!(u64).range(1..=60_000))]
    timeout_ms: u64,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Step {
    Into,
    Over,
    Out,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum WaitPhase {
    Paused,
    Running,
    Finished,
}

impl WaitPhase {
    fn phase(self) -> Phase {
        match self {
            Self::Paused => Phase::Paused,
            Self::Running => Phase::Running,
            Self::Finished => Phase::Finished,
        }
    }
}

pub fn run(command: &DebugCommand, json: bool) -> Result<()> {
    use DebugCommand::*;
    let (controller, control) = match command {
        Demo {
            endpoint,
            running,
            observe_only,
            interval_ms,
            pause_timeout_ms,
            duration_ms,
        } => {
            ensure!(
                endpoint
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("cedbg")),
                "请给调试端点使用 .cedbg 文件扩展名"
            );
            let mut options = DemoTarget::options();
            options.allow_control = !observe_only;
            options.pause_on_entry = !running && !observe_only;
            options.pause_timeout_ms = *pause_timeout_ms;
            options.interval_ms = Some(*interval_ms);
            let target = DemoTarget::start(endpoint, options)
                .with_context(|| format!("启动练习调试目标 {}", endpoint.display()))?;
            state_output(endpoint, target.state(), !observe_only)?.write(json)?;
            return target
                .run(
                    &AtomicBool::new(false),
                    duration_ms.map(Duration::from_millis),
                )
                .context("调试演示运行失败");
        }
        List { directory } => return list(directory)?.write(json),
        Status { endpoint } => {
            let client = DebugClient::connect(endpoint)?;
            return state_output(endpoint, &client.read()?, client.writable())?.write(json);
        }
        Wait {
            endpoint,
            phase,
            after,
            timeout_ms,
        } => {
            let client = DebugClient::connect(endpoint)?;
            let state = wait_for(
                &client,
                *after,
                phase.phase(),
                Duration::from_millis(*timeout_ms),
            )?;
            return state_output(endpoint, &state, client.writable())?.write(json);
        }
        Trace { endpoint, out } => {
            let state = DebugClient::connect(endpoint)?.read()?;
            if let Some(path) = out {
                ensure!(
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("cetrace")),
                    "请给调试轨迹使用 .cetrace 文件扩展名"
                );
                state.trace.save(path, false)?;
            }
            return trace_output(&state.trace, None, out.as_deref())?.write(json);
        }
        Replay { input, event } => {
            let trace = ce_core::debugger::Trace::load(input)?;
            return trace_output(&trace, *event, None)?.write(json);
        }
        Pause(controller) => (controller, Control::Pause),
        Resume(controller) => (controller, Control::Resume),
        Step {
            controller, mode, ..
        } => {
            let mode = match mode {
                self::Step::Into => StepMode::Into,
                self::Step::Over => StepMode::Over,
                self::Step::Out => StepMode::Out,
            };
            (controller, Control::Step { mode })
        }
        Break {
            controller,
            label,
            file,
            line,
            condition,
        } => {
            let trigger = if let Some(label) = label {
                Trigger::Label {
                    label: label.clone(),
                }
            } else {
                Trigger::Line {
                    file: file.clone().context("需要文件名")?,
                    line: line.context("需要行号")?,
                }
            };
            let breakpoint = Breakpoint {
                trigger,
                condition: condition.clone(),
            };
            (controller, Control::Add { breakpoint })
        }
        Watch {
            controller,
            variable,
            condition,
        } => {
            let trigger = Trigger::Change {
                variable: variable.clone(),
            };
            let breakpoint = Breakpoint {
                trigger,
                condition: condition.clone(),
            };
            (controller, Control::Add { breakpoint })
        }
        Clear(controller) => (controller, Control::Clear),
        Remove { controller, id } => (controller, Control::Remove { id: *id }),
        Interval {
            controller,
            milliseconds,
        } => (
            controller,
            Control::Interval {
                milliseconds: *milliseconds,
            },
        ),
    };
    let client = DebugClient::connect(&controller.endpoint)?;
    let previous = client.read()?;
    let revision = controller.revision.unwrap_or(previous.control_revision);
    let timeout = Duration::from_millis(controller.timeout_ms);
    let state = client.command(revision, control, timeout)?;
    let response =
        if matches!(command, Step { no_wait: false, .. }) && state.phase == Phase::Running {
            wait_for(
                &client,
                previous.latest().map_or(0, |event| event.sequence),
                Phase::Paused,
                timeout,
            )?
        } else {
            state
        };
    state_output(&controller.endpoint, &response, client.writable())?.write(json)
}

fn wait_for(
    client: &DebugClient,
    after: u64,
    phase: Phase,
    timeout: Duration,
) -> Result<DebugState> {
    let start = Instant::now();
    loop {
        let state = client.read()?;
        ensure!(!state.stale(), "目标心跳超时");
        if state.phase == phase
            && (after == 0 || state.latest().is_some_and(|event| event.sequence > after))
        {
            return Ok(state);
        }
        ensure!(state.phase != Phase::Finished, "目标已结束，未等到指定事件");
        if start.elapsed() >= timeout {
            bail!("等待目标进入指定状态超时，可以用 debug status 查看当前状态");
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn list(directory: &Path) -> Result<Output> {
    let list = list_targets(directory)?;
    let mut plain = format!(
        "已发布的目标共 {} 个，跳过 {} 个无效或非活动端点。\n",
        list.targets.len(),
        list.skipped
    );
    let mut targets = Vec::new();
    for target in list.targets {
        writeln!(
            plain,
            "{}  {}  {}  {}",
            terminal_field(&target.name),
            target.phase,
            if target.allow_control {
                "可控制"
            } else {
                "只读"
            },
            terminal_field(&target.path.to_string_lossy())
        )?;
        targets.push(
            json!({"name":target.name, "phase":target.phase, "control":target.allow_control,
            "endpoint":target.path.display().to_string()}),
        );
    }
    if list.truncated {
        writeln!(plain, "目录或目标数量超过显示上限。")?;
    }
    Ok(Output::new(
        plain,
        json!({"targets":targets, "truncated":list.truncated, "skipped":list.skipped}),
    ))
}

fn format_event(plain: &mut String, event: &TraceEvent) -> Result<()> {
    let frame = &event.point.frames[0];
    writeln!(
        plain,
        "#{}  +{} ms  {}  {}  {}:{}",
        event.sequence,
        event.elapsed_ms,
        event.reason,
        event.point.label,
        terminal_field(&frame.file),
        frame.line
    )?;
    if !event.point.statement.is_empty() {
        writeln!(plain, "  {}", terminal_field(&event.point.statement))?;
    }
    if let Some(source) = &frame.source {
        for (offset, text) in source.lines.iter().enumerate() {
            let line = source.first_line + offset as u32;
            let marker = if frame.line == line { ">" } else { " " };
            writeln!(plain, "  {marker} {line:4} | {}", terminal_field(text))?;
        }
    }
    for (index, frame) in event.point.frames.iter().enumerate() {
        writeln!(
            plain,
            "  [{index}] {}  {}:{}",
            terminal_field(&frame.function),
            terminal_field(&frame.file),
            frame.line
        )?;
    }
    for variable in &event.point.variables {
        writeln!(
            plain,
            "  {} ({}) = {}",
            variable.name,
            variable.value.type_name(),
            terminal_field(&variable.value.to_string())
        )?;
    }
    Ok(())
}

fn state_output(path: &Path, state: &DebugState, writable: bool) -> Result<Output> {
    let mut plain = format!(
        "{}  {}  {}  控制版本 {}\n",
        terminal_field(&state.trace.target),
        state.phase,
        if state.stale() {
            "心跳超时"
        } else if writable && state.can_request() {
            "可控制"
        } else {
            "只读"
        },
        state.control_revision
    );
    writeln!(
        plain,
        "调试端点 {}",
        terminal_field(&path.to_string_lossy())
    )?;
    let linked = state.linked_buffer.map(|_| linked_buffer_path(path));
    if let Some(path) = &linked {
        writeln!(
            plain,
            "数据端点 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    if let Some(interval) = state.interval_ms {
        writeln!(plain, "检查点间隔 {interval} ms")?;
    }
    if let Some(event) = state.latest() {
        format_event(&mut plain, event)?;
    }
    for rule in &state.rules {
        let breakpoint = &rule.breakpoint;
        let suffix = breakpoint
            .condition
            .as_ref()
            .map_or_else(String::new, |v| format!("  当 {v}"));
        writeln!(
            plain,
            "断点 {}  {}{}",
            rule.id,
            breakpoint.trigger,
            terminal_field(&suffix)
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "name":state.trace.target, "endpoint":path.display().to_string(),
            "data_endpoint":linked.map(|path| path.display().to_string()),
            "phase":state.phase, "controllable":state.can_request() && writable,
            "stale":state.stale(), "revision":state.control_revision,
            "interval_ms":state.interval_ms, "pause_timeout_ms":state.pause_timeout_ms,
            "stepping":state.stepping, "latest":state.latest(), "rules":state.rules,
            "events":state.trace.events.len(), "truncated":state.trace.truncated()
        }),
    ))
}

fn trace_output(trace: &Trace, selected: Option<u64>, saved: Option<&Path>) -> Result<Output> {
    let mut plain = format!(
        "{}  保留 {} 个事件\n",
        terminal_field(&trace.target),
        trace.events.len()
    );
    if trace.truncated() {
        writeln!(plain, "事件记录仅保留最近一段。")?;
    }
    if let Some(path) = saved {
        writeln!(plain, "已保存 {}", terminal_field(&path.to_string_lossy()))?;
    }
    let events = trace
        .events
        .iter()
        .filter(|event| selected.is_none_or(|v| v == event.sequence))
        .collect::<Vec<_>>();
    ensure!(selected.is_none() || !events.is_empty(), "轨迹中没有此事件");
    for event in &events {
        format_event(&mut plain, event)?;
    }
    Ok(Output::new(
        plain,
        json!({
            "name":trace.target, "events":events, "truncated":trace.truncated(),
            "saved":saved.map(|path| path.display().to_string())
        }),
    ))
}
