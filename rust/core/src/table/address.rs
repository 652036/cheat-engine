use std::{collections::BTreeMap, fmt, str::FromStr};

use crate::{Error, Result, Snapshot, parse_address};

/// Named base addresses provided by the caller for this snapshot.
pub type ModuleMap = BTreeMap<String, u64>;

pub const MAX_POINTER_OFFSETS: usize = 64;
const MAX_ADDRESS_EXPRESSION_BYTES: usize = 1024;
const MAX_MODULE_NAME_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum AddressBase {
    Absolute(u64),
    /// Cheat Engine's literal `0`: usable as a direct address, skipped by relative descendants.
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
    /// Steps in execution order, each applied after a little-endian pointer read.
    pub offsets: Vec<i64>,
}

impl Address {
    pub fn absolute(address: u64) -> Self {
        Self {
            base: AddressBase::Absolute(address),
            offsets: Vec::new(),
        }
    }

    /// Parse a hexadecimal absolute address, module base with optional offset, or
    /// parent-relative offset. A leading sign without a base means parent-relative.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_ADDRESS_EXPRESSION_BYTES {
            return Err(invalid("地址表达式为空或超出长度限制"));
        }
        let base = if text == "0" {
            AddressBase::ZeroPlaceholder
        } else if text.starts_with(['+', '-']) {
            AddressBase::Parent(parse_address_offset(text)?)
        } else if let Some(quoted) = text.strip_prefix('"') {
            let (name, suffix) = quoted
                .split_once('"')
                .ok_or_else(|| invalid("模块名称的双引号未闭合"))?;
            module_base(name, suffix)?
        } else if let Ok(address) = parse_address(text) {
            AddressBase::Absolute(address)
        } else if text.starts_with("0x")
            || text.starts_with("0X")
            || text.starts_with('$')
            || text.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid("绝对地址的十六进制数值无效"));
        } else {
            // Minus may also be part of a module name. Start with the last
            // candidate and split only when a complete hexadecimal suffix follows.
            let module_and_offset = text
                .char_indices()
                .rev()
                .filter(|&(index, ch)| index != 0 && matches!(ch, '+' | '-'))
                .find(|&(index, _)| parse_address_offset(&text[index..]).is_ok());
            let (name, suffix) = module_and_offset
                .map(|(index, _)| text.split_at(index))
                .unwrap_or((text, ""));
            let name = name.trim();
            if !name
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | '/' | '\\' | ':'))
            {
                return Err(invalid(
                    "不支持该地址表达式，请使用十六进制地址或模块名加偏移",
                ));
            }
            module_base(name, suffix)?
        };
        Ok(Self {
            base,
            offsets: Vec::new(),
        })
    }

    /// Editable base expression, excluding the pointer steps.
    pub fn base_expression(&self) -> String {
        match &self.base {
            AddressBase::Absolute(0) => "00000000".to_owned(),
            AddressBase::Absolute(address) => format!("{address:X}"),
            AddressBase::ZeroPlaceholder => "0".to_owned(),
            AddressBase::Module { name, offset } => {
                if *offset == 0 {
                    format!("\"{name}\"")
                } else {
                    format!("\"{name}\"{offset}", offset = format_signed_offset(*offset))
                }
            }
            AddressBase::Parent(offset) => format_signed_offset(*offset),
        }
    }

    /// Resolve against the immutable bytes of a snapshot. Pointer width is in bytes.
    pub fn resolve(
        &self,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
        parent: Option<u64>,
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
            AddressBase::Module { name, offset } => {
                add_offset(module_address(modules, name)?, *offset)?
            }
            AddressBase::Parent(offset) => {
                let parent = parent.ok_or_else(|| invalid("缺少相对地址所需的上级条目地址"))?;
                add_offset(parent, *offset)?
            }
        };
        for (index, offset) in self.offsets.iter().copied().enumerate() {
            let pointer = image.read(address, pointer_width).map_err(|err| {
                Error::Invalid(format!(
                    "无法读取指针链第 {} 步的地址 {address:X}（{err}）",
                    index + 1
                ))
            })?;
            let mut bytes = [0; 8];
            bytes[..pointer_width].copy_from_slice(pointer);
            address = add_offset(u64::from_le_bytes(bytes), offset)?;
        }
        Ok(address)
    }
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
        for &offset in &self.offsets {
            write!(formatter, " → {}", format_signed_offset(offset))?;
        }
        Ok(())
    }
}

/// Parse an explicitly signed or unsigned hexadecimal offset as an `i64`.
pub fn parse_address_offset(text: &str) -> Result<i64> {
    let text = text.trim();
    let (negative, magnitude) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = i128::from(parse_address(magnitude.trim())?);
    let signed = if negative { -magnitude } else { magnitude };
    i64::try_from(signed).map_err(|_| invalid("十六进制偏移超出有符号 64 位范围"))
}

pub(crate) fn add_offset(address: u64, offset: i64) -> Result<u64> {
    address
        .checked_add_signed(offset)
        .ok_or_else(|| invalid("地址加上偏移后溢出"))
}

fn module_base(name: &str, suffix: &str) -> Result<AddressBase> {
    if name.trim().is_empty()
        || name.len() > MAX_MODULE_NAME_BYTES
        || name.contains('"')
        || name.chars().any(char::is_control)
    {
        return Err(invalid("模块名称为空或包含无效字符"));
    }
    let suffix = suffix.trim();
    let offset = if suffix.is_empty() {
        0
    } else if suffix.starts_with(['+', '-']) {
        parse_address_offset(suffix)?
    } else {
        return Err(invalid("模块名称后应当是带符号的偏移"));
    };
    Ok(AddressBase::Module {
        name: name.to_owned(),
        offset,
    })
}

fn module_address(modules: &ModuleMap, name: &str) -> Result<u64> {
    if let Some(&address) = modules.get(name) {
        return Ok(address);
    }
    let mut matches = modules
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, &address)| address);
    let address = matches
        .next()
        .ok_or_else(|| Error::Invalid(format!("快照缺少模块基址 {name}")))?;
    if matches.next().is_some() {
        return Err(Error::Invalid(format!("模块名称 {name} 对应多个基址")));
    }
    Ok(address)
}

fn format_signed_offset(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    format!("{sign}{:X}", offset.unsigned_abs())
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}
