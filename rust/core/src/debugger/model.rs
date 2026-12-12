//! Data supplied by an instrumented program, and the debugger's closed set of controls.
use super::{invalid, now_ms};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::VecDeque, fmt, str::FromStr};

pub const MAX_BREAKPOINTS: usize = 64;
pub const MAX_EVENTS: usize = 192;
pub(crate) const MAX_EVENT_BYTES: usize = 8192;
pub(crate) const MAX_HISTORY_BYTES: usize = 256 * 1024;
pub(crate) const MAX_RECEIPTS: usize = 16;
pub(crate) const STALE_AFTER_MS: u64 = 4_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
/// One explicit, independent value. Addresses and object references are never resolved.
pub enum DebugValue {
    Signed(i64),
    Unsigned(u64),
    Float(f64),
    Boolean(bool),
    Text(String),
}

impl fmt::Display for DebugValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Signed(v) => write!(f, "{v}"),
            Self::Unsigned(v) => write!(f, "{v}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::Boolean(v) => write!(f, "{v}"),
            Self::Text(v) => write!(f, "{v:?}"),
        }
    }
}

impl DebugValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Signed(_) => "i64",
            Self::Unsigned(_) => "u64",
            Self::Float(_) => "f64",
            Self::Boolean(_) => "bool",
            Self::Text(_) => "text",
        }
    }

    fn validate(&self) -> Result<()> {
        match self {
            Self::Float(v) if !v.is_finite() => Err(invalid("调试变量需要有限浮点数")),
            Self::Text(v) if v.len() > 1024 => Err(invalid("调试变量文字不可超过 1024 字节")),
            _ => Ok(()),
        }
    }

    fn compare(&self, other: &Self) -> Option<Ordering> {
        use DebugValue::*;
        match (self, other) {
            (Signed(x), Signed(y)) => Some(x.cmp(y)),
            (Unsigned(x), Unsigned(y)) => Some(x.cmp(y)),
            (Signed(x), Unsigned(y)) => Some(i128::from(*x).cmp(&i128::from(*y))),
            (Unsigned(x), Signed(y)) => Some(i128::from(*x).cmp(&i128::from(*y))),
            (Float(x), Float(y)) => x.partial_cmp(y),
            // Preserve the integer's precision instead of converting it to f64.
            (Float(x), Signed(y)) => Some(float_vs_integer(*x, i128::from(*y))),
            (Float(x), Unsigned(y)) => Some(float_vs_integer(*x, i128::from(*y))),
            (Signed(x), Float(y)) => Some(float_vs_integer(*y, i128::from(*x)).reverse()),
            (Unsigned(x), Float(y)) => Some(float_vs_integer(*y, i128::from(*x)).reverse()),
            (Text(x), Text(y)) => Some(x.cmp(y)),
            (Boolean(x), Boolean(y)) => Some(x.cmp(y)),
            _ => None,
        }
    }
}

fn float_vs_integer(float: f64, integer: i128) -> Ordering {
    (float as i128)
        .cmp(&integer)
        .then_with(|| float.fract().partial_cmp(&0.0).unwrap_or(Ordering::Equal))
}

impl From<i64> for DebugValue {
    fn from(v: i64) -> Self {
        Self::Signed(v)
    }
}
impl From<u64> for DebugValue {
    fn from(v: u64) -> Self {
        Self::Unsigned(v)
    }
}
impl From<i32> for DebugValue {
    fn from(v: i32) -> Self {
        Self::Signed(v.into())
    }
}
impl From<u32> for DebugValue {
    fn from(v: u32) -> Self {
        Self::Unsigned(v.into())
    }
}
impl From<f64> for DebugValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<bool> for DebugValue {
    fn from(v: bool) -> Self {
        Self::Boolean(v)
    }
}
impl From<String> for DebugValue {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}
impl From<&str> for DebugValue {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variable {
    pub name: String,
    pub value: DebugValue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceExcerpt {
    pub first_line: u32,
    pub lines: Vec<String>,
}

impl SourceExcerpt {
    fn validate(&self, line: u32) -> Result<()> {
        if self.first_line == 0
            || !(1..=25).contains(&self.lines.len())
            || self
                .first_line
                .checked_add(self.lines.len() as u32 - 1)
                .is_none()
            || line < self.first_line
            || (line - self.first_line) as usize >= self.lines.len()
        {
            return Err(invalid("源码片段必须包含当前行，且不得超过 25 行"));
        }
        let mut bytes = 0;
        for text in &self.lines {
            bytes += text.len();
            if bytes > 2048 || text.len() > 512 || text.chars().any(char::is_control) {
                return Err(invalid(
                    "源码片段总长不能超过 2048 字节，每行最多 512 字节且不能包含控制字符",
                ));
            }
        }
        Ok(())
    }

    pub fn line(&self, number: u32) -> Option<&str> {
        self.lines
            .get(number.checked_sub(self.first_line)? as usize)
            .map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub function: String,
    pub file: String,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceExcerpt>,
}

impl Frame {
    pub fn at(function: impl Into<String>, file: impl Into<String>, line: u32) -> Self {
        Self {
            function: function.into(),
            file: file.into(),
            line,
            source: None,
        }
    }

    /// Captures the caller's source location, excluding build directory paths.
    #[track_caller]
    pub fn here(function: impl Into<String>) -> Self {
        let location = std::panic::Location::caller();
        Self::at(
            function,
            location
                .file()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default(),
            location.line(),
        )
    }

    /// Include only the requested lines of source *provided by the caller*.
    /// This never resolves a file name. Use a trusted string such as include_str!.
    pub fn with_source(mut self, source: &str, before: u32, after: u32) -> Result<Self> {
        if before.saturating_add(after) >= 25 || self.line == 0 {
            return Err(invalid("源码片段需要有效行号和最多 25 行上下文"));
        }
        let first_line = self.line.saturating_sub(before).max(1);
        let count = self.line - first_line + 1 + after;
        let lines = source
            .lines()
            .skip(first_line as usize - 1)
            .take(count as usize)
            .map(|text| {
                if text.len() > 512 {
                    return Err(invalid("源码片段每行最多 512 字节"));
                }
                Ok(text.replace('\t', "    "))
            })
            .collect::<Result<Vec<_>>>()?;
        let excerpt = SourceExcerpt { first_line, lines };
        excerpt.validate(self.line)?;
        self.source = Some(excerpt);
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// The current source frame, its explicitly supplied callers, and opt-in variables.
pub struct Checkpoint {
    pub label: String,
    pub statement: String,
    pub frames: Vec<Frame>,
    pub variables: Vec<Variable>,
}

impl Checkpoint {
    pub fn new(label: impl Into<String>, frame: Frame) -> Self {
        Self {
            label: label.into(),
            statement: String::new(),
            frames: vec![frame],
            variables: vec![],
        }
    }

    #[must_use]
    pub fn statement(mut self, text: impl Into<String>) -> Self {
        self.statement = text.into();
        self
    }

    #[must_use]
    pub fn caller(mut self, frame: Frame) -> Self {
        self.frames.push(frame);
        self
    }

    #[must_use]
    pub fn variable(mut self, name: impl Into<String>, value: impl Into<DebugValue>) -> Self {
        self.variables.push(Variable {
            name: name.into(),
            value: value.into(),
        });
        self
    }

    pub fn get(&self, name: &str) -> Option<&DebugValue> {
        self.variables
            .iter()
            .find(|v| v.name == name)
            .map(|v| &v.value)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_name(&self.label)?;
        if !(1..=32).contains(&self.frames.len()) || self.variables.len() > 64 {
            return Err(invalid("检查点需要 1 至 32 个栈帧，最多 64 个变量"));
        }
        if !self.statement.is_empty() {
            validate_text(&self.statement, 1024)?;
        }
        for frame in &self.frames {
            validate_text(&frame.file, 256)?;
            validate_text(&frame.function, 128)?;
            if frame.line == 0 {
                return Err(invalid("源码行号必须大于零"));
            }
            if let Some(source) = &frame.source {
                source.validate(frame.line)?;
            }
        }
        for (i, variable) in self.variables.iter().enumerate() {
            validate_name(&variable.name)?;
            variable.value.validate()?;
            if self.variables[..i].iter().any(|v| v.name == variable.name) {
                return Err(invalid("检查点中包含同名变量"));
            }
        }
        Ok(())
    }
}

pub(crate) fn validate_text(text: &str, max: usize) -> Result<()> {
    if text.is_empty() || text.len() > max || text.chars().any(char::is_control) {
        Err(invalid(format!(
            "文字不可为空、包含控制字符或超过 {max} 字节"
        )))
    } else {
        Ok(())
    }
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    if name.len() > 96
        || name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Err(invalid(
            "名称仅支持字母、数字、下划线、短横线和点，长度为 1 至 96 字节",
        ))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Comparison {
    #[serde(rename = "==")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = ">")]
    Gt,
}

impl Comparison {
    const OPS: [(&'static str, Comparison); 6] = [
        ("==", Self::Eq),
        ("!=", Self::Ne),
        ("<=", Self::Le),
        (">=", Self::Ge),
        ("<", Self::Lt),
        (">", Self::Gt),
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A single typed comparison. No expressions, function calls or evaluation engine.
pub struct Condition {
    pub name: String,
    pub comparison: Comparison,
    pub value: DebugValue,
}

impl Condition {
    pub fn matches(&self, point: &Checkpoint) -> bool {
        let Some(order) = point
            .get(&self.name)
            .and_then(|value| value.compare(&self.value))
        else {
            return false;
        };
        match self.comparison {
            Comparison::Eq => order.is_eq(),
            Comparison::Ne => order.is_ne(),
            Comparison::Le => order.is_le(),
            Comparison::Ge => order.is_ge(),
            Comparison::Lt => order.is_lt(),
            Comparison::Gt => order.is_gt(),
        }
    }
}

impl fmt::Display for Condition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let operator = Comparison::OPS
            .iter()
            .find(|(_, op)| *op == self.comparison)
            .unwrap()
            .0;
        write!(f, "{} {operator} {}", self.name, self.value)
    }
}

impl FromStr for Condition {
    type Err = crate::Error;

    fn from_str(text: &str) -> Result<Self> {
        if text.len() > 2048 {
            return Err(invalid("断点条件过长"));
        }
        let (name, tail) = text.split_at(
            text.find(['=', '!', '>', '<'])
                .ok_or_else(|| invalid("需要单个比较条件，如 health <= 73"))?,
        );
        let name = name.trim();
        validate_name(name)?;
        let (right, comparison) = Comparison::OPS
            .iter()
            .find_map(|(operator, op)| tail.strip_prefix(operator).map(|rhs| (rhs.trim(), *op)))
            .ok_or_else(|| invalid("条件支持 ==、!=、<、<=、>、>="))?;
        let value = if right.starts_with('"') {
            DebugValue::Text(
                serde_json::from_str(right).map_err(|_| invalid("文字条件请用双引号包围"))?,
            )
        } else if let Ok(boolean) = right.parse::<bool>() {
            DebugValue::Boolean(boolean)
        } else if let Ok(number) = right.parse::<i64>() {
            DebugValue::Signed(number)
        } else if let Ok(number) = right.parse::<u64>() {
            DebugValue::Unsigned(number)
        } else if right.contains(['.', 'e', 'E']) {
            DebugValue::Float(right.parse().map_err(|_| invalid("浮点条件无效"))?)
        } else {
            return Err(invalid(
                "条件右值需要有效的整数、浮点数、布尔值或带引号的文本",
            ));
        };
        value.validate()?;
        Ok(Self {
            name: name.to_owned(),
            comparison,
            value,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// Stop at a named checkpoint.
    Label { label: String },
    /// Exact match against the published source file name and line.
    Line { file: String, line: u32 },
    /// Stop when a variable differs from its value at the preceding checkpoint.
    Change { variable: String },
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Label { label } => f.write_str(label),
            Self::Line { file, line } => write!(f, "{file}:{line}"),
            Self::Change { variable } => write!(f, "{variable} 变化"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Breakpoint {
    pub trigger: Trigger,
    pub condition: Option<Condition>,
}

impl Breakpoint {
    pub fn validate(&self) -> Result<()> {
        match &self.trigger {
            Trigger::Label { label } => validate_name(label)?,
            Trigger::Change { variable } => validate_name(variable)?,
            Trigger::Line { file, line } => {
                validate_text(file, 256)?;
                if *line == 0 {
                    return Err(invalid("行号必须大于零"));
                }
            }
        }
        if let Some(condition) = &self.condition {
            validate_name(&condition.name)?;
            condition.value.validate()?;
        }
        if super::json_write(self)?.len() > 2048 {
            return Err(invalid("断点编码不能超过 2048 字节"));
        }
        Ok(())
    }

    pub(crate) fn matches(&self, previous: Option<&Checkpoint>, point: &Checkpoint) -> bool {
        if self
            .condition
            .as_ref()
            .is_some_and(|condition| !condition.matches(point))
        {
            return false;
        }
        match &self.trigger {
            Trigger::Label { label } => point.label == *label,
            Trigger::Line { file, line } => {
                // An active frame hits on each visit. A published caller hits only
                // when its call site first appears at that depth, not on every
                // subsequent checkpoint inside the called function.
                let here = |frame: &Frame| frame.file == *file && frame.line == *line;
                point.frames.iter().rev().enumerate().any(|(depth, frame)| {
                    here(frame)
                        && (depth + 1 == point.frames.len()
                            || !previous
                                .and_then(|p| p.frames.iter().rev().nth(depth))
                                .is_some_and(here))
                })
            }
            Trigger::Change { variable } => {
                let prior = previous.and_then(|p| p.get(variable));
                prior
                    .zip(point.get(variable))
                    .is_some_and(|(before, after)| before != after)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: u64,
    pub breakpoint: Breakpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepMode {
    Into,
    Over,
    Out,
}

impl fmt::Display for StepMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Into => "单步进入",
            Self::Over => "单步跳过",
            Self::Out => "跳出",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum DebugCommand {
    Pause,
    Resume,
    Step { mode: StepMode },
    Add { breakpoint: Breakpoint },
    Remove { id: u64 },
    Clear,
    Interval { milliseconds: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Paused,
    Finished,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Running => "运行中",
            Self::Paused => "已暂停",
            Self::Finished => "已结束",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reason {
    Entry,
    Checkpoint,
    Paused,
    Breakpoint { id: u64 },
    Step { mode: StepMode },
    Updated,
    Timeout,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry => f.write_str("入口"),
            Self::Checkpoint => f.write_str("检查点"),
            Self::Paused => f.write_str("手动暂停"),
            Self::Breakpoint { id } => write!(f, "命中断点 {id}"),
            Self::Step { mode } => mode.fmt(f),
            Self::Updated => f.write_str("目标更新"),
            Self::Timeout => f.write_str("暂停超时，已恢复"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceEvent {
    pub sequence: u64,
    pub elapsed_ms: u64,
    pub reason: Reason,
    pub point: Checkpoint,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    pub target: String,
    pub events: VecDeque<TraceEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub request: u64,
    pub rejection: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebugState {
    pub phase: Phase,
    pub control_revision: u64,
    pub heartbeat_ms: u64,
    pub allow_control: bool,
    pub pause_timeout_ms: u64,
    pub interval_ms: Option<u64>,
    /// Only an identity is exchanged. No paths or program names are resolved.
    pub linked_buffer: Option<[u8; 16]>,
    pub stepping: Option<StepMode>,
    pub rules: Vec<Rule>,
    pub receipts: VecDeque<Receipt>,
    pub trace: Trace,
}

impl DebugState {
    pub fn latest(&self) -> Option<&TraceEvent> {
        self.trace.events.back()
    }

    pub fn stale(&self) -> bool {
        self.phase != Phase::Finished && self.heartbeat_ms.abs_diff(now_ms()) > STALE_AFTER_MS
    }

    pub fn can_request(&self) -> bool {
        self.phase != Phase::Finished && !self.stale() && self.allow_control
    }

    pub(crate) fn next_request(&self) -> Result<u64> {
        self.receipts
            .back()
            .map_or(0, |r| r.request)
            .checked_add(1)
            .ok_or_else(|| invalid("调试请求序号已用尽"))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.trace.validate()?;
        if self.control_revision == 0
            || self.heartbeat_ms == 0
            || self.rules.len() > MAX_BREAKPOINTS
            || self.receipts.len() > MAX_RECEIPTS
            || self.stepping.is_some() && self.phase != Phase::Running
            || !(100..=3_600_000).contains(&self.pause_timeout_ms)
            || self.interval_ms.is_some_and(|v| !(10..=5_000).contains(&v))
            || self.phase == Phase::Paused && (self.latest().is_none() || !self.allow_control)
        {
            return Err(invalid("调试状态的控制参数无效"));
        }
        let mut previous = 0;
        for rule in &self.rules {
            if rule.id <= previous {
                return Err(invalid("断点编号顺序无效"));
            }
            rule.breakpoint.validate()?;
            previous = rule.id;
        }
        previous = 0;
        for receipt in &self.receipts {
            if receipt.request <= previous {
                return Err(invalid("调试回执编号顺序无效"));
            }
            if let Some(text) = receipt.rejection.as_deref() {
                validate_text(text, 512)?;
            }
            previous = receipt.request;
        }
        Ok(())
    }
}
