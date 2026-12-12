//! Declarative CT metadata. Key descriptions are inert until a desktop user
//! explicitly enables a particular binding for the current table and image.

use super::{Table, TableEntry};
use crate::{Error, Kind, Number, Result, ValueType};
use std::{collections::BTreeSet, str::FromStr};

pub const MAX_DROPDOWN_ITEMS: usize = 2048;
pub const MAX_RECORD_HOTKEYS: usize = 32;
pub const MAX_TABLE_SYMBOLS: usize = 4096;
pub const MAX_METADATA_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RecordMeta {
    /// Six-digit TColor representation used by CE (BBGGRR).
    pub color: Option<u32>,
    pub zero_terminate: bool,
    /// Traditional CE stores a boolean code-page marker but no concrete
    /// encoding. Keep its byte width while refusing to guess the charset.
    pub unresolved_code_page: bool,
    /// A CE type name is a label, never executable or sufficient to decode bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_name: Option<String>,
    pub options: RecordOptions,
    pub dropdown: Option<DropDown>,
    pub dropdown_link: Option<String>,
    pub hotkeys: Vec<RecordHotkey>,
}

impl Default for RecordMeta {
    fn default() -> Self {
        Self {
            color: None,
            zero_terminate: true,
            unresolved_code_page: false,
            custom_name: None,
            options: RecordOptions::default(),
            dropdown: None,
            dropdown_link: None,
            hotkeys: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct RecordOptions {
    pub hide_children: bool,
    pub always_hide_children: bool,
    pub manual_expand: bool,
    pub allow_manual_expand: bool,
    pub activate_children: bool,
    pub deactivate_children: bool,
    pub recursive_set_value: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct DropDown {
    pub items: Vec<DropDownItem>,
    pub read_only: bool,
    pub description_only: bool,
    pub display_as_item: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DropDownItem {
    pub value: String,
    pub label: String,
}

impl DropDown {
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > MAX_METADATA_BYTES {
            return Err(invalid("下拉列表超出 64 KiB 上限"));
        }
        let mut list = Self::default();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if list.items.len() >= MAX_DROPDOWN_ITEMS {
                return Err(invalid("下拉列表最多包含 2048 项"));
            }
            let (value, label) = line
                .split_once(':')
                .ok_or_else(|| Error::Invalid(format!("下拉列表第 {} 行缺少冒号", index + 1)))?;
            let value = value.trim();
            if value.is_empty() {
                return Err(invalid("下拉项的值不能为空"));
            }
            list.items.push(DropDownItem {
                value: value.to_owned(),
                label: label.to_owned(),
            });
        }
        if list.items.is_empty() {
            return Err(invalid("下拉列表没有可用项目"));
        }
        Ok(list)
    }

    pub fn as_text(&self) -> String {
        let mut text = String::new();
        for item in &self.items {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&item.value);
            text.push(':');
            text.push_str(&item.label);
        }
        text
    }

    pub fn display(&self, raw: &str) -> String {
        self.display_with(raw, |value| value.eq_ignore_ascii_case(raw))
    }

    pub(super) fn display_for(&self, entry: &TableEntry, raw: &str) -> String {
        let numeric = entry
            .value_type
            .is_some_and(|ty| ty.kind().is_numeric() || ty.kind() == Kind::Bits);
        self.display_with(raw, |value| {
            if value.eq_ignore_ascii_case(raw) {
                return true;
            }
            if !numeric || value == "*" {
                return false;
            }
            // The CE file can use shorter or longer zero padding than the
            // formatted display, including bit sets crossing two bytes.
            let old = [0u8; 9];
            entry
                .encode_value(value, &old)
                .and_then(|bytes| entry.format_value(&bytes))
                .is_ok_and(|v| v == raw)
        })
    }

    fn display_with(&self, raw: &str, matches: impl Fn(&str) -> bool) -> String {
        if !self.display_as_item {
            return raw.to_owned();
        }
        if let Some(item) = self
            .items
            .iter()
            .find(|i| i.value != "*" && matches(&i.value))
        {
            if self.description_only {
                return item.label.clone();
            }
            return format!("{raw} : {}", item.label);
        }
        if self.read_only
            && self.description_only
            && let Some(fallback) = self.items.iter().find(|i| i.value == "*")
        {
            return fallback.label.clone();
        }
        raw.to_owned()
    }

    pub(crate) fn edit_value<'a>(
        &'a self,
        entry: &TableEntry,
        input: &'a str,
        old: &[u8],
    ) -> Result<&'a str> {
        // A literal value takes priority when its text also names another item.
        if self
            .items
            .iter()
            .any(|i| i.value != "*" && i.value == input)
        {
            return Ok(input);
        }
        let mut by_label = self
            .items
            .iter()
            .filter(|i| !input.is_empty() && i.value != "*" && i.label == input);
        if let Some(item) = by_label.next() {
            if by_label.next().is_some() {
                return Err(invalid("下拉项名称重复，请直接选择数值"));
            }
            return Ok(&item.value);
        }
        if !self.read_only {
            return Ok(input);
        }
        // CE can format the same integer using different amounts of zero padding.
        let ty = super::entry_type(entry)?;
        if ty.kind().is_numeric() || ty.kind() == Kind::Bits {
            let requested = entry.encode_value(input, old)?;
            if self.items.iter().filter(|i| i.value != "*").any(|i| {
                entry
                    .encode_value(&i.value, old)
                    .is_ok_and(|candidate| candidate == requested)
            }) {
                return Ok(input);
            }
        }
        Err(invalid("只读下拉列表只能选择已定义的数值"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum RecordAction {
    Toggle,
    AllowIncrease,
    AllowDecrease,
    Activate,
    Deactivate,
    Set,
    Increase,
    Decrease,
}

impl RecordAction {
    pub const ALL: [Self; 8] = [
        Self::Toggle,
        Self::AllowIncrease,
        Self::AllowDecrease,
        Self::Activate,
        Self::Deactivate,
        Self::Set,
        Self::Increase,
        Self::Decrease,
    ];

    pub const fn ce_name(self) -> &'static str {
        match self {
            Self::Toggle => "Toggle Activation",
            Self::AllowIncrease => "Toggle Activation Allow Increase",
            Self::AllowDecrease => "Toggle Activation Allow Decrease",
            Self::Activate => "Activate",
            Self::Deactivate => "Deactivate",
            Self::Set => "Set Value",
            Self::Increase => "Increase Value",
            Self::Decrease => "Decrease Value",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Toggle => "切换冻结",
            Self::AllowIncrease => "切换只增",
            Self::AllowDecrease => "切换只减",
            Self::Activate => "冻结",
            Self::Deactivate => "解冻",
            Self::Set => "设为",
            Self::Increase => "增加",
            Self::Decrease => "减少",
        }
    }

    pub const fn needs_value(self) -> bool {
        matches!(self, Self::Set | Self::Increase | Self::Decrease)
    }
}

impl FromStr for RecordAction {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|action| action.ce_name().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| invalid("不支持的热键操作"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RecordHotkey {
    pub id: Option<u32>,
    pub action: RecordAction,
    /// Virtual key codes, only interpreted inside this application when armed.
    pub keys: Vec<u16>,
    pub value: String,
    pub description: String,
    pub enabled_in_file: bool,
    pub only_while_down: bool,
}

impl RecordHotkey {
    /// Conservative application binding. Other CE keys round-trip as data only.
    pub fn binding(&self) -> Option<char> {
        if !self.enabled_in_file
            || self.only_while_down
            || self.keys.len() != 3
            || !self.keys.contains(&17)
            || !self.keys.contains(&18)
        {
            return None;
        }
        let key = self.keys.iter().copied().find(|&k| k != 17 && k != 18)?;
        let key = char::from_u32(u32::from(key))?;
        (key.is_ascii_uppercase() || key.is_ascii_digit()).then_some(key)
    }

    pub fn validate(&self) -> Result<()> {
        if self.keys.is_empty()
            || self.keys.len() > 5
            || self.keys.iter().any(|key| !(1..=255).contains(key))
            || self.keys.iter().collect::<BTreeSet<_>>().len() != self.keys.len()
        {
            return Err(invalid("热键组合需要 1 至 5 个互不重复的有效键码"));
        }
        if self.value.len() > MAX_METADATA_BYTES
            || self.description.len() > MAX_METADATA_BYTES
            || self.id.is_some_and(|id| id > i32::MAX as u32)
        {
            return Err(invalid("热键的数值、描述或编号超出上限"));
        }
        Ok(())
    }
}

impl Table {
    /// Resolve a dropdown link without enabling any table action. Never choose
    /// an arbitrary target when duplicate descriptions are present.
    pub fn dropdown(&self, id: u64) -> Result<Option<&DropDown>> {
        let entry = self
            .entry(id)
            .ok_or_else(|| invalid("下拉列表所属的条目不存在"))?;
        self.dropdown_for(entry)
    }

    pub(super) fn dropdown_for<'a>(
        &'a self,
        mut entry: &'a TableEntry,
    ) -> Result<Option<&'a DropDown>> {
        let mut seen = BTreeSet::new();
        while let Some(name) = entry.metadata.dropdown_link.as_ref() {
            if !seen.insert(entry.id) || seen.len() > 64 {
                return Err(invalid("下拉列表链接形成循环或过深"));
            }
            let mut matches = self
                .iter()
                .filter(|candidate| candidate.description == *name);
            entry = matches
                .next()
                .ok_or_else(|| invalid("下拉列表链接的目标不存在"))?;
            if matches.next().is_some() {
                return Err(invalid("下拉列表链接的名称不唯一"));
            }
        }
        if !seen.is_empty() && entry.metadata.dropdown.is_none() {
            return Err(invalid("链接的条目没有下拉列表"));
        }
        Ok(entry.metadata.dropdown.as_ref())
    }
}

impl TableEntry {
    pub fn unresolved_custom(&self) -> bool {
        self.value_type
            .is_some_and(|ty| ty.kind() == Kind::UnboundCustom)
    }

    pub fn unresolved_type(&self) -> bool {
        self.metadata.unresolved_code_page || self.unresolved_custom()
    }

    pub fn encode_value(&self, value: &str, old: &[u8]) -> Result<Vec<u8>> {
        let ty = super::entry_type(self)?;
        if ty.kind() == Kind::Bits && !self.show_hex && !self.show_binary {
            let parsed = value
                .trim()
                .parse::<u64>()
                .map_err(|_| invalid("位字段需要无符号十进制数值"))?;
            return ty.encode(&format!("{parsed:X}"), old, true);
        }
        let mut bytes = ty.encode(value, old, self.show_hex)?;
        if ty.kind().is_text() {
            let written = match ty.kind() {
                Kind::Utf8 => value.len(),
                Kind::CodePage(encoding) => encoding.encode(value)?.len(),
                _ => value.encode_utf16().count() * 2,
            };
            // CE's ZeroTerminate=0 replaces exactly the encoded units. It
            // does not erase unrelated bytes in the rest of the fixed field.
            if !self.metadata.zero_terminate {
                let old = old
                    .get(..ty.width())
                    .ok_or_else(|| invalid("写入字符串前需要完整字段数据"))?;
                bytes[written..].copy_from_slice(&old[written..]);
            }
        }
        Ok(bytes)
    }

    pub fn format_value(&self, bytes: &[u8]) -> Result<String> {
        let ty = super::entry_type(self)?;
        if ty.kind() == Kind::Bits && !self.show_hex && !self.show_binary {
            return match ty.number(bytes)? {
                Number::Int(bits) => Ok(bits.to_string()),
                Number::Float(_) => Err(invalid("无法读取位字段")),
            };
        }
        ty.format(bytes, self.show_hex)
    }

    /// Return a canonical display literal for an incremental hotkey.
    pub fn adjusted_value(&self, bytes: &[u8], amount: &str, increase: bool) -> Result<String> {
        let ty = super::entry_type(self)?;
        if !ty.kind().is_numeric() {
            return Err(invalid("增减值操作需要整数或浮点数条目"));
        }
        let result = match ty.number(bytes)? {
            Number::Int(current) => {
                let delta = ty.integer_delta(amount)?;
                let value = if increase {
                    current + delta
                } else {
                    current - delta
                };
                match ty.kind() {
                    Kind::Custom(format) => format.format_units(value),
                    _ => value.to_string(),
                }
            }
            Number::Float(current) => {
                let delta = amount
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| invalid("增减量需要非负浮点数"))?;
                let value = if increase {
                    current + delta
                } else {
                    current - delta
                };
                if !value.is_finite() || delta < 0.0 {
                    return Err(invalid("浮点增减量或结果无效"));
                }
                value.to_string()
            }
        };
        let updated = ty.encode(&result, bytes, false)?;
        if let Number::Float(value) = ty.number(&updated)?
            && !value.is_finite()
        {
            return Err(invalid("浮点增减结果超出范围"));
        }
        self.format_value(&updated)
    }

    pub fn signed(&self, signed: bool) -> Result<ValueType> {
        let ty = super::entry_type(self)?;
        if !ty.kind().is_int() {
            return Err(invalid("仅整数支持切换有符号显示"));
        }
        let kind = match (ty.width(), signed) {
            (1, false) => Kind::U8,
            (1, true) => Kind::I8,
            (2, false) => Kind::U16,
            (2, true) => Kind::I16,
            (4, false) => Kind::U32,
            (4, true) => Kind::I32,
            (8, false) => Kind::U64,
            (8, true) => Kind::I64,
            _ => return Err(invalid("不支持的整数宽度")),
        };
        let kind = if let Kind::Custom(format) = ty.kind() {
            Kind::Custom(crate::NumericFormat::new(
                kind,
                format.is_big_endian(),
                format.decimals(),
            )?)
        } else {
            kind
        };
        ValueType::new(kind, ty.width())
    }
}

fn invalid(msg: &str) -> Error {
    Error::Invalid(msg.to_owned())
}
