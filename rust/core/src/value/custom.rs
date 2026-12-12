//! Data-only numeric formats. A name imported from CE is never a definition.
//! The descriptor contains no callbacks, offsets, script text or external state.

use super::{Error, Kind, Number, Result, ValueType, integer_range};
use std::{fmt, str::FromStr};

/// A fixed-width numeric storage type, byte order and decimal scale.
///
/// For example, i32be:2 stores 12.34 as the big-endian signed integer 1234.
/// Integers and their differences are compared in exact storage units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NumericFormat {
    // An index avoids a recursive Kind -> NumericFormat -> Kind type and
    // prevents non-numeric and nested custom formats from being constructed.
    storage: u8,
    big_endian: bool,
    decimals: u8,
}

impl NumericFormat {
    pub const BASES: [Kind; 10] = [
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
    ];
    pub const MAX_DECIMALS: u8 = 18;

    /// Only native integers can have a non-zero decimal scale.
    pub fn new(base: Kind, big_endian: bool, decimals: u8) -> Result<Self> {
        let storage = Self::BASES
            .iter()
            .position(|&kind| base == kind)
            .ok_or_else(|| Error::Invalid("自定义数值需要原生整数或浮点存储类型".into()))?;
        if decimals > Self::MAX_DECIMALS || (base.is_float() && decimals != 0) {
            return Err(Error::Invalid("仅整数可配置 0 至 18 位定点小数".into()));
        }
        Ok(Self {
            storage: storage as u8,
            big_endian,
            decimals,
        })
    }

    pub const fn base(self) -> Kind {
        Self::BASES[self.storage as usize]
    }

    pub const fn is_big_endian(self) -> bool {
        self.big_endian
    }

    pub const fn decimals(self) -> u8 {
        self.decimals
    }

    pub fn width(self) -> usize {
        self.native().width()
    }

    fn native(self) -> ValueType {
        ValueType::new(self.base(), 0).expect("the base is a native numeric type")
    }

    fn little_endian(self, field: &[u8]) -> [u8; 8] {
        let mut bytes = [0; 8];
        bytes[..field.len()].copy_from_slice(field);
        if self.big_endian {
            bytes[..field.len()].reverse();
        }
        bytes
    }

    pub(super) fn number(self, field: &[u8]) -> Result<Number> {
        self.native().number(&self.little_endian(field))
    }

    pub(super) fn format(self, field: &[u8], hex: bool) -> Result<String> {
        let bytes = self.little_endian(field);
        if !hex
            && self.decimals != 0
            && let Number::Int(units) = self.native().number(&bytes)?
        {
            return Ok(self.format_units(units));
        }
        self.native().format(&bytes, hex)
    }

    pub(crate) fn format_units(self, units: i128) -> String {
        if self.decimals == 0 {
            return units.to_string();
        }
        let scale = 10u128.pow(u32::from(self.decimals));
        let magnitude = units.unsigned_abs();
        let sign = if units < 0 { "-" } else { "" };
        format!(
            "{sign}{}.{:0width$}",
            magnitude / scale,
            magnitude % scale,
            width = usize::from(self.decimals)
        )
    }

    pub(super) fn encode(self, input: &str, hex: bool) -> Result<Vec<u8>> {
        let native = self.native();
        let mut bytes = if self.decimals != 0 && !hex {
            let units = parse_fixed(input, self.decimals)?;
            let (width, signed) = self.base().integer().expect("fixed point uses integers");
            let (min, max) = integer_range(width, signed);
            if !(min..=max).contains(&units) {
                return Err(Error::Invalid(format!(
                    "{self} 数值须在 {} 和 {} 之间",
                    self.format_units(min),
                    self.format_units(max)
                )));
            }
            units.to_le_bytes()[..width].to_vec()
        } else {
            native.encode(input, &[], hex)?
        };
        if self.base().is_float()
            && let Number::Float(value) = native.number(&bytes)?
        {
            let mantissa = input.split(['e', 'E']).next().unwrap_or_default();
            if !value.is_finite()
                || (!hex && value == 0.0 && mantissa.bytes().any(|c| matches!(c, b'1'..=b'9')))
            {
                return Err(Error::Invalid(format!("需要 {self} 范围内的有限浮点数")));
            }
        }
        if self.big_endian {
            bytes.reverse();
        }
        Ok(bytes)
    }
}

impl ValueType {
    /// Deltas are unsigned and can span the entire signed range of a field.
    pub(crate) fn integer_delta(self, input: &str) -> Result<i128> {
        super::check_value_text_len(input)?;
        if let Kind::Custom(format) = self.kind
            && format.decimals != 0
        {
            return parse_fixed(input, format.decimals)
                .and_then(|units| {
                    u64::try_from(units).map_err(|_| {
                        Error::Invalid("定点变化量须为非负数且不能超出 64 位存储范围".into())
                    })
                })
                .map(i128::from);
        }
        input
            .trim()
            .parse::<u64>()
            .map(i128::from)
            .map_err(|_| Error::Invalid("整数变化量必须是非负的 64 位整数".into()))
    }
}

fn parse_fixed(input: &str, decimals: u8) -> Result<i128> {
    let invalid = || {
        Error::Invalid(format!(
            "需要能精确表示为 {decimals} 位定点小数的十进制数值"
        ))
    };
    let input = input.trim();
    let digits = input.strip_prefix(['+', '-']).unwrap_or(input);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|digit| digit.is_ascii_digit())
    {
        return Err(invalid());
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > usize::from(decimals) {
        return Err(invalid());
    }
    let mut units = 0i128;
    for digit in whole.bytes().chain(fraction.bytes()) {
        units = units
            .checked_mul(10)
            .and_then(|v| v.checked_add(i128::from(digit - b'0')))
            .ok_or_else(invalid)?;
    }
    units = units
        .checked_mul(10i128.pow(u32::from(decimals) - fraction.len() as u32))
        .ok_or_else(invalid)?;
    Ok(if input.starts_with('-') {
        -units
    } else {
        units
    })
}

impl fmt::Display for NumericFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}",
            self.base(),
            if self.big_endian { "be" } else { "le" }
        )?;
        if self.decimals != 0 {
            write!(f, ":{}", self.decimals)?;
        }
        Ok(())
    }
}

impl FromStr for NumericFormat {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let invalid = || Error::Invalid("自定义格式应为 u16be、i32le:2 或 f64be 等".into());
        let text = text.trim();
        if !text.is_ascii() || text.len() > 8 {
            return Err(invalid());
        }
        let text = text.to_ascii_lowercase();
        let (base, digits) = text
            .split_once(':')
            .map_or((text.as_str(), None), |(base, digits)| (base, Some(digits)));
        let (name, big_endian) = if let Some(name) = base.strip_suffix("be") {
            (name, true)
        } else {
            (base.strip_suffix("le").ok_or_else(invalid)?, false)
        };
        let base = Self::BASES
            .into_iter()
            .find(|kind| name == kind.name())
            .ok_or_else(invalid)?;
        let decimals = if let Some(digits) = digits {
            if base.is_float()
                || digits.len() > 2
                || !digits.bytes().all(|digit| digit.is_ascii_digit())
            {
                return Err(invalid());
            }
            digits.parse::<u8>().map_err(|_| invalid())?
        } else {
            0
        };
        Self::new(base, big_endian, decimals)
    }
}

impl TryFrom<String> for NumericFormat {
    type Error = Error;

    fn try_from(text: String) -> Result<Self> {
        text.parse()
    }
}

impl From<NumericFormat> for String {
    fn from(format: NumericFormat) -> Self {
        format.to_string()
    }
}

impl ValueType {
    /// CT and CSX store only a reference to a host-specific type. Only our
    /// explicit descriptor can bind it. Never infer it from the CE name.
    pub(crate) fn from_ce_custom(
        name: Option<&str>,
        definition: Option<&str>,
        width: Option<usize>,
    ) -> Result<(Self, Option<String>)> {
        if name.is_some_and(|name| name.len() > 4096) {
            return Err(Error::Invalid("自定义类型名称超过 4096 字节".into()));
        }
        let mut name = name.map(str::to_owned);
        let ty = if let Some(format) = definition.and_then(|s| s.parse::<NumericFormat>().ok())
            && width.is_none_or(|width| width == format.width())
        {
            if name.as_deref() == Some(&format!("CE-RS {format}")) {
                name = None;
            }
            Self::new(Kind::Custom(format), 0)?
        } else {
            Self::unbound_custom(width.unwrap_or(0))
        };
        Ok((ty, name))
    }

    pub(crate) fn ce_custom_name(self, name: Option<&str>) -> Result<Option<String>> {
        if name.is_some_and(|name| name.len() > 4096) {
            return Err(Error::Invalid("自定义类型名称超过 4096 字节".into()));
        }
        match self.kind {
            Kind::Custom(format) => Ok(Some(
                name.map_or_else(|| format!("CE-RS {format}"), str::to_owned),
            )),
            Kind::UnboundCustom => Ok(name.map(str::to_owned)),
            _ if name.is_none() => Ok(None),
            _ => Err(Error::Invalid("普通类型不能带有自定义类型名称".into())),
        }
    }
}
