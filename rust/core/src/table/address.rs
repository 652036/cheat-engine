//! Deterministic address syntax. Only literal module/symbol names, bounded
//! integer arithmetic and little-endian reads inside the input image are used.

use std::{collections::BTreeMap, fmt, str::FromStr};

use crate::{Error, Result, Snapshot, parse_address};

pub type ModuleMap = BTreeMap<String, u64>;
pub const MAX_POINTER_OFFSETS: usize = 64;
pub(super) const MAX_ADDRESS_EXPRESSION_BYTES: usize = 4096;
const MAX_MODULE_NAME_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AddressBase {
    Absolute(u64),
    /// CE's literal "0" is skipped by relative descendants.
    ZeroPlaceholder,
    Module {
        name: String,
        offset: i64,
    },
    Parent(i64),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Address {
    pub base: AddressBase,
    /// The offsets are stored in execution order. The CT offsets element
    /// stores the same sequence in reverse order.
    pub offsets: Vec<i64>,
}

/// Both a captured image and a proposed edit can supply pointer bytes.
/// No caller can select a source outside the current snapshot.
pub(super) trait PointerSource {
    fn pointer_bytes(&self, address: u64, width: usize) -> Result<[u8; 8]>;
}

impl PointerSource for Snapshot {
    fn pointer_bytes(&self, address: u64, width: usize) -> Result<[u8; 8]> {
        let mut bytes = [0; 8];
        bytes[..width].copy_from_slice(self.read(address, width)?);
        Ok(bytes)
    }
}

impl Address {
    pub fn absolute(address: u64) -> Self {
        Self {
            base: AddressBase::Absolute(address),
            offsets: Vec::new(),
        }
    }

    /// CE syntax such as [["example.exe"+20]+18]-4, symbol+10 and +08.
    /// Arithmetic is hexadecimal by default; # marks a decimal term.
    pub fn parse(text: &str) -> Result<Self> {
        if text.is_empty() || text.len() > MAX_ADDRESS_EXPRESSION_BYTES {
            return Err(invalid("地址表达式为空或超出长度限制"));
        }
        let mut text = text.trim();
        let mut depth = 0;
        while let Some(rest) = text.strip_prefix('[') {
            depth += 1;
            if depth > MAX_POINTER_OFFSETS {
                return Err(invalid("指针链超出长度限制"));
            }
            text = rest.trim_start();
        }
        // Delimiters inside quoted module names are literal.
        let quoted_end = if let Some(s) = text.strip_prefix('"') {
            s.find('"')
                .ok_or_else(|| invalid("模块名称的双引号未闭合"))?
                + 2
        } else {
            0
        };
        let tail = &text[quoted_end..];
        if tail.contains(['[', '"']) {
            return Err(invalid("不支持混合或未闭合的地址表达式"));
        }
        let mut terms = tail.split(']');
        let base_len = quoted_end + terms.next().unwrap_or_default().len();
        let base = parse_base(text[..base_len].trim())?;
        let mut offsets = Vec::with_capacity(depth);
        for term in terms {
            if offsets.len() == depth {
                return Err(invalid("指针表达式右括号过多"));
            }
            offsets.push(sum_offsets(term)?);
        }
        if offsets.len() != depth {
            return Err(invalid("指针表达式缺少右括号"));
        }
        Ok(Self { base, offsets })
    }

    /// Editable base without pointer dereferences.
    pub fn base_expression(&self) -> String {
        match &self.base {
            AddressBase::Absolute(0) => "00000000".to_owned(),
            AddressBase::Absolute(address) => format!("{address:X}"),
            AddressBase::ZeroPlaceholder => "0".to_owned(),
            AddressBase::Module { name, offset } => {
                let mut result = format!("\"{name}\"");
                if *offset != 0 {
                    result.push_str(&format_signed_offset(*offset));
                }
                result
            }
            AddressBase::Parent(offset) => format_signed_offset(*offset),
        }
    }

    /// A parseable expression suitable for the address editor or clipboard.
    pub fn expression(&self) -> String {
        let mut expression = "[".repeat(self.offsets.len());
        expression.push_str(&self.base_expression());
        for offset in &self.offsets {
            expression.push(']');
            if *offset != 0 {
                expression.push_str(&format_signed_offset(*offset));
            }
        }
        expression
    }

    pub fn resolve(
        &self,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
        parent: Option<u64>,
    ) -> Result<u64> {
        self.resolve_with(image, pointer_width, parent, |name| {
            lookup(modules, name)?
                .copied()
                .ok_or_else(|| Error::Invalid(format!("快照缺少模块基址 {name}")))
        })
    }

    pub(super) fn resolve_with(
        &self,
        image: &dyn PointerSource,
        pointer_width: usize,
        parent: Option<u64>,
        lookup: impl FnOnce(&str) -> Result<u64>,
    ) -> Result<u64> {
        if !matches!(pointer_width, 4 | 8) {
            return Err(invalid("指针宽度必须为 4 或 8 字节"));
        }
        if self.offsets.len() > MAX_POINTER_OFFSETS {
            return Err(invalid("指针链超出长度限制"));
        }
        let mut address = match &self.base {
            AddressBase::Absolute(address) => *address,
            AddressBase::ZeroPlaceholder => 0,
            AddressBase::Module { name, offset } => add_offset(lookup(name)?, *offset)?,
            AddressBase::Parent(offset) => {
                let parent = parent.ok_or_else(|| invalid("缺少相对地址所需的上级条目地址"))?;
                add_offset(parent, *offset)?
            }
        };
        for (index, offset) in self.offsets.iter().copied().enumerate() {
            let bytes = image.pointer_bytes(address, pointer_width).map_err(|err| {
                Error::Invalid(format!(
                    "无法读取指针链第 {} 步的地址 {address:X}（{err}）",
                    index + 1
                ))
            })?;
            address = add_offset(u64::from_le_bytes(bytes), offset)?;
        }
        Ok(address)
    }
}

fn parse_base(text: &str) -> Result<AddressBase> {
    if text.is_empty() {
        return Err(invalid("地址基址为空"));
    }
    if text == "0" {
        return Ok(AddressBase::ZeroPlaceholder);
    }
    if text.starts_with(['+', '-']) {
        return Ok(AddressBase::Parent(sum_offsets(text)?));
    }
    if let Some(quoted) = text.strip_prefix('"') {
        let (name, suffix) = quoted
            .split_once('"')
            .ok_or_else(|| invalid("模块名称的双引号未闭合"))?;
        return named_base(name, suffix);
    }
    // A dash may be part of an unquoted module name. Prefer a trailing
    // arithmetic suffix, and quote ambiguous literal names when exporting.
    let mut split = text.len();
    for (index, c) in text
        .char_indices()
        .rev()
        .filter(|(_, c)| matches!(c, '+' | '-'))
    {
        if parse_address_offset(&text[index..split]).is_ok() {
            split = index;
        } else if c == '+' {
            return Err(invalid("加号后应为十六进制或 # 十进制偏移"));
        } else {
            break;
        }
    }
    let head = text[..split].trim();
    let tail = &text[split..];
    if head.is_empty() || head.ends_with(['+', '-']) {
        return Err(invalid("地址表达式缺少完整基址或偏移"));
    }
    if let Ok(base) = unsigned(head) {
        return Ok(AddressBase::Absolute(add_offset(base, sum_offsets(tail)?)?));
    }
    if head.starts_with("0x")
        || head.starts_with("0X")
        || head.starts_with(['$', '#'])
        || head.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid("绝对地址的十六进制数值无效"));
    }
    if !head
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | '/' | '\\' | ':'))
    {
        return Err(invalid(
            "不支持该地址表达式，请使用十六进制地址或模块名加偏移",
        ));
    }
    named_base(head, tail)
}

fn named_base(name: &str, suffix: &str) -> Result<AddressBase> {
    validate_name(name)?;
    Ok(AddressBase::Module {
        name: name.to_owned(),
        offset: sum_offsets(suffix)?,
    })
}

pub(super) fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty()
        || name.len() > MAX_MODULE_NAME_BYTES
        || name.contains('"')
        || name.chars().any(char::is_control)
    {
        return Err(invalid("模块或符号名为空、过长或包含无效字符"));
    }
    Ok(())
}

pub(super) fn lookup<'a, T>(map: &'a BTreeMap<String, T>, name: &str) -> Result<Option<&'a T>> {
    if let Some(value) = map.get(name) {
        return Ok(Some(value));
    }
    let mut matches = map.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name));
    let found = matches.next().map(|(_, value)| value);
    if matches.next().is_some() {
        return Err(Error::Invalid(format!("模块或符号名称 {name} 不唯一")));
    }
    Ok(found)
}

impl FromStr for Address {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        Self::parse(text)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.base_expression())?;
        for offset in &self.offsets {
            write!(formatter, " → {}", format_signed_offset(*offset))?;
        }
        Ok(())
    }
}

fn unsigned(text: &str) -> Result<u64> {
    if let Some(decimal) = text.strip_prefix('#') {
        if decimal.is_empty() || !decimal.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid("# 后应为非负十进制整数"));
        }
        decimal
            .parse()
            .map_err(|_| invalid("十进制地址超出 64 位范围"))
    } else {
        parse_address(text)
    }
}

/// Parse one hexadecimal or explicitly decimal signed pointer offset.
pub fn parse_address_offset(text: &str) -> Result<i64> {
    let text = text.trim();
    let (negative, magnitude) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = i128::from(unsigned(magnitude.trim())?);
    let signed = if negative { -magnitude } else { magnitude };
    i64::try_from(signed).map_err(|_| invalid("偏移超出有符号 64 位范围"))
}

fn sum_offsets(suffix: &str) -> Result<i64> {
    let mut text = suffix.trim();
    let mut value = 0i64;
    while !text.is_empty() {
        if !text.starts_with(['+', '-']) {
            return Err(invalid("偏移需以加号或减号开始"));
        }
        let end = text[1..]
            .find(['+', '-'])
            .map_or(text.len(), |index| index + 1);
        let term = parse_address_offset(&text[..end])?;
        value = value
            .checked_add(term)
            .ok_or_else(|| invalid("累加偏移超出范围"))?;
        text = &text[end..];
    }
    Ok(value)
}

pub(crate) fn add_offset(address: u64, offset: i64) -> Result<u64> {
    address
        .checked_add_signed(offset)
        .ok_or_else(|| invalid("地址加上偏移后溢出"))
}

pub(super) fn format_signed_offset(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    format!("{sign}{:X}", offset.unsigned_abs())
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}
