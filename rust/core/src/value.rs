use crate::{Error, Result};
mod custom;
mod legacy;
pub use custom::NumericFormat;
pub use legacy::LegacyEncoding;
use std::fmt::{self, Write};
use std::str::FromStr;

/// 一个类型化字段可以覆盖的最大字节数。
pub const MAX_VALUE_WIDTH: usize = 1024 * 1024;
pub(crate) const MAX_VALUE_TEXT_LEN: usize = 4 * MAX_VALUE_WIDTH;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Utf8,
    Utf16,
    CodePage(LegacyEncoding),
    Bytes,
    Bits,
    Group,
    Custom(NumericFormat),
    /// A CE table or layout retained a type name without a usable definition.
    /// Only importers can create this inert placeholder.
    #[serde(skip)]
    UnboundCustom,
}

impl Kind {
    pub const fn storage_kind(self) -> Self {
        match self {
            Self::Custom(format) => format.base(),
            other => other,
        }
    }

    pub const fn is_big_endian(self) -> bool {
        matches!(self, Self::Custom(format) if format.is_big_endian())
    }

    pub fn is_int(self) -> bool {
        self.storage_kind().integer().is_some()
    }

    pub fn is_float(self) -> bool {
        matches!(self.storage_kind(), Self::F32 | Self::F64)
    }

    pub const fn is_text(self) -> bool {
        matches!(self, Self::Utf8 | Self::Utf16 | Self::CodePage(_))
    }

    pub fn is_numeric(self) -> bool {
        self.is_int() || self.is_float()
    }

    fn integer(self) -> Option<(usize, bool)> {
        Some(match self {
            Self::U8 => (1, false),
            Self::U16 => (2, false),
            Self::U32 => (4, false),
            Self::U64 => (8, false),
            Self::I8 => (1, true),
            Self::I16 => (2, true),
            Self::I32 => (4, true),
            Self::I64 => (8, true),
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Utf8 => "utf8",
            Self::Utf16 => "utf16",
            Self::CodePage(encoding) => encoding.name(),
            Self::Bytes => "bytes",
            Self::Bits => "bits",
            Self::Group => "group",
            Self::Custom(_) => "custom",
            Self::UnboundCustom => "unbound-custom",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Custom(format) => format.fmt(formatter),
            _ => formatter.write_str(self.name()),
        }
    }
}

impl FromStr for Kind {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let text = text.trim();
        [
            Self::U8,
            Self::U16,
            Self::U32,
            Self::U64,
            Self::I8,
            Self::I16,
            Self::I32,
            Self::I64,
            Self::F32,
            Self::F64,
            Self::Utf8,
            Self::Utf16,
            Self::Bytes,
            Self::Bits,
            Self::Group,
        ]
        .into_iter()
        .find(|kind| text.eq_ignore_ascii_case(kind.name()))
        .or_else(|| text.parse().ok().map(Self::CodePage))
        .or_else(|| text.parse().ok().map(Self::Custom))
        .ok_or_else(|| Error::Invalid(format!("未知的值类型：{text}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    /// Exact storage units. For fixed point, divide by 10^decimals for display.
    Int(i128),
    Float(f64),
}

/// 固定宽度的值类型。内置数值使用小端序。文本长度以编码单元计，位字段长度以位计。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValueType {
    kind: Kind,
    len: usize,
    bit_start: u8,
}

impl ValueType {
    /// 数值类型使用固有宽度。其余类型需要非零长度。
    pub fn new(kind: Kind, len: usize) -> Result<Self> {
        if let Some((width, _)) = kind.integer() {
            return Ok(Self {
                kind,
                len: width,
                bit_start: 0,
            });
        }
        let len = match kind {
            Kind::Custom(format) => format.width(),
            Kind::UnboundCustom => {
                return Err(Error::Invalid(
                    "自定义类型尚未绑定，请先指定数值格式".into(),
                ));
            }
            Kind::F32 => 4,
            Kind::F64 => 8,
            Kind::Bits => return Self::bits(0, len),
            _ => len,
        };
        let max_len = if kind == Kind::Utf16 {
            MAX_VALUE_WIDTH / 2
        } else {
            MAX_VALUE_WIDTH
        };
        if !(1..=max_len).contains(&len) {
            return Err(Error::Invalid(format!(
                "{kind} 的长度必须介于 1 和 {max_len} 之间"
            )));
        }
        Ok(Self {
            kind,
            len,
            bit_start: 0,
        })
    }

    /// A CSX field declares a byte width. A legacy CT has only a name, so
    /// its unknown width stays zero. Neither can be used for I/O or scans.
    pub(crate) fn unbound_custom(width: usize) -> Self {
        Self {
            kind: Kind::UnboundCustom,
            len: width,
            bit_start: 0,
        }
    }

    /// 从首字节低位开始计数的位字段，可跨越相邻字节。
    pub fn bits(start: u8, len: usize) -> Result<Self> {
        if start > 7 || !(1..=64).contains(&len) {
            return Err(Error::Invalid(
                "位偏移须介于 0 和 7 之间，位数须介于 1 和 64 之间".into(),
            ));
        }
        Ok(Self {
            kind: Kind::Bits,
            len,
            bit_start: start,
        })
    }

    pub fn width(self) -> usize {
        match self.kind {
            Kind::Utf16 => self.len * 2,
            Kind::Bits => (self.len + usize::from(self.bit_start)).div_ceil(8),
            _ => self.len,
        }
    }

    pub fn len(self) -> usize {
        self.len
    }

    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    pub fn kind(self) -> Kind {
        self.kind
    }

    pub fn bit_start(self) -> u8 {
        self.bit_start
    }

    pub fn format(self, data: &[u8], hex: bool) -> Result<String> {
        let data = self.field(data)?;
        if let Kind::Custom(format) = self.kind {
            return format.format(data, hex);
        }
        if self.kind.is_numeric() && hex {
            let digits = self.width() * 2;
            return Ok(format!("{:0digits$X}", read_le(data)));
        }
        if let Some((width, signed)) = self.kind.integer() {
            return Ok(integer_from_raw(read_le(data), width, signed).to_string());
        }
        Ok(match self.kind {
            Kind::F32 => f32::from_bits(read_le(data) as u32).to_string(),
            Kind::F64 => f64::from_bits(read_le(data) as u64).to_string(),
            Kind::CodePage(encoding) => {
                let text = data.split(|byte| *byte == 0).next().unwrap_or(data);
                encoding
                    .decode(text)
                    .ok_or_else(|| {
                        Error::Invalid(format!("无效或截断的 {} 字符串", encoding.label()))
                    })?
                    .into_owned()
            }
            Kind::Utf8 => {
                let text = data.split(|byte| *byte == 0).next().unwrap_or(data);
                std::str::from_utf8(text)
                    .map_err(|error| Error::Invalid(format!("无效的 UTF-8：{error}")))?
                    .to_owned()
            }
            Kind::Utf16 => {
                let units = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .take_while(|unit| *unit != 0);
                char::decode_utf16(units)
                    .collect::<std::result::Result<String, _>>()
                    .map_err(|error| Error::Invalid(format!("无效的 UTF-16：{error}")))?
            }
            Kind::Bytes | Kind::Group => format_bytes(data),
            Kind::Bits if hex => {
                let digits = self.len.div_ceil(4);
                format!("{:0digits$X}", self.extract_bits(data))
            }
            Kind::Bits => {
                let len = self.len;
                format!("{:0len$b}", self.extract_bits(data))
            }
            _ => unreachable!("integer types handled above"),
        })
    }

    /// 文本剩余空间以零填充。位字段通过旧值保留相邻位。
    pub fn encode(self, value: &str, old: &[u8], hex: bool) -> Result<Vec<u8>> {
        check_value_text_len(value)?;
        if let Some((width, signed)) = self.kind.integer() {
            let value = parse_integer(value, width, signed, hex)?;
            return Ok(value.to_le_bytes()[..width].to_vec());
        }
        Ok(match self.kind {
            Kind::Custom(format) => format.encode(value, hex)?,
            Kind::UnboundCustom => return Err(Error::Invalid("未绑定的自定义类型禁止写入".into())),
            Kind::F32 | Kind::F64 if hex => {
                let raw = parse_hex(value)?;
                let max = (1u128 << (self.width() * 8)) - 1;
                if raw > max {
                    return Err(Error::Invalid("十六进制浮点位模式超出范围".into()));
                }
                raw.to_le_bytes()[..self.width()].to_vec()
            }
            Kind::F32 => (parse_float(value, Kind::F32)? as f32)
                .to_le_bytes()
                .to_vec(),
            Kind::F64 => parse_float(value, Kind::F64)?.to_le_bytes().to_vec(),
            Kind::CodePage(encoding) => {
                let mut encoded = encoding.encode(value)?;
                self.check_text_len(encoded.len())?;
                encoded.resize(self.width(), 0);
                encoded
            }
            Kind::Utf8 => {
                self.check_text_len(value.len())?;
                let mut encoded = vec![0; self.width()];
                encoded[..value.len()].copy_from_slice(value.as_bytes());
                encoded
            }
            Kind::Utf16 => {
                self.check_text_len(value.encode_utf16().count())?;
                let mut encoded = vec![0; self.width()];
                for (unit, pair) in value.encode_utf16().zip(encoded.as_chunks_mut::<2>().0) {
                    *pair = unit.to_le_bytes();
                }
                encoded
            }
            Kind::Bytes | Kind::Group => parse_bytes(value, self.len)?,
            Kind::Bits => {
                let old = self.field(old)?;
                let value = self.parse_bits(value, hex)?;
                let mask = self.bits_mask() << self.bit_start;
                let merged = (read_le(old) & !mask) | (value << self.bit_start);
                merged.to_le_bytes()[..self.width()].to_vec()
            }
            _ => unreachable!("integer types handled above"),
        })
    }

    pub fn number(self, data: &[u8]) -> Result<Number> {
        let data = self.field(data)?;
        if let Some((width, signed)) = self.kind.integer() {
            return Ok(Number::Int(integer_from_raw(read_le(data), width, signed)));
        }
        Ok(match self.kind {
            Kind::Custom(format) => format.number(data)?,
            Kind::F32 => Number::Float(f32::from_bits(read_le(data) as u32) as f64),
            Kind::F64 => Number::Float(f64::from_bits(read_le(data) as u64)),
            Kind::Bits => Number::Int(self.extract_bits(data) as i128),
            _ => return Err(Error::Invalid(format!("{} 不支持数值比较", self.kind))),
        })
    }

    pub fn parse_number(self, value: &str, hex: bool) -> Result<Number> {
        check_value_text_len(value)?;
        if let Some((width, signed)) = self.kind.integer() {
            return Ok(Number::Int(parse_integer(value, width, signed, hex)?));
        }
        match self.kind {
            Kind::Custom(_) => self.number(&self.encode(value, &[], hex)?),
            Kind::F32 | Kind::F64 if hex => self.number(&self.encode(value, &[], true)?),
            Kind::F32 | Kind::F64 => Ok(Number::Float(parse_float(value, self.kind)?)),
            Kind::Bits => Ok(Number::Int(self.parse_bits(value, hex)? as i128)),
            _ => Err(Error::Invalid(format!("{} 不支持数值比较", self.kind))),
        }
    }

    fn field(self, data: &[u8]) -> Result<&[u8]> {
        if self.kind == Kind::UnboundCustom {
            return Err(Error::Invalid("未绑定的自定义类型禁止读取".into()));
        }
        data.get(..self.width())
            .ok_or_else(|| Error::Invalid(format!("{} 需要 {} 字节", self.kind, self.width())))
    }

    fn check_text_len(self, len: usize) -> Result<()> {
        if len > self.len {
            Err(Error::Invalid(format!(
                "文本需要 {len} 个编码单元，字段最多容纳 {} 个",
                self.len
            )))
        } else {
            Ok(())
        }
    }

    fn bits_mask(self) -> u128 {
        (1u128 << self.len) - 1
    }

    fn extract_bits(self, data: &[u8]) -> u128 {
        (read_le(data) >> self.bit_start) & self.bits_mask()
    }

    fn parse_bits(self, value: &str, hex: bool) -> Result<u128> {
        let value = value.trim();
        let parsed = if hex {
            parse_hex(value)?
        } else {
            let digits = value
                .strip_prefix("0b")
                .or_else(|| value.strip_prefix("0B"))
                .unwrap_or(value);
            if digits.is_empty() || !digits.bytes().all(|byte| matches!(byte, b'0' | b'1')) {
                return Err(Error::Invalid("需要二进制位串".into()));
            }
            u128::from_str_radix(digits, 2)
                .map_err(|_| Error::Invalid("二进制位串超出范围".into()))?
        };
        if parsed > self.bits_mask() {
            return Err(Error::Invalid(format!("位字段最多容纳 {} 位", self.len)));
        }
        Ok(parsed)
    }
}

/// 解析可带 `0x` 或 `$` 前缀的 64 位十六进制绝对地址。
pub fn parse_address(text: &str) -> Result<u64> {
    check_value_text_len(text)?;
    let value = parse_hex(text)?;
    u64::try_from(value).map_err(|_| Error::Invalid("地址超出 64 位范围".into()))
}

pub(crate) fn check_value_text_len(text: &str) -> Result<()> {
    if text.len() > MAX_VALUE_TEXT_LEN {
        return Err(Error::Invalid("值和模式的输入文本不可超过 4 MiB".into()));
    }
    Ok(())
}

fn parse_hex(text: &str) -> Result<u128> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .or_else(|| text.strip_prefix('$'))
        .unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Invalid(format!("无效的十六进制值：{text}")));
    }
    u128::from_str_radix(digits, 16).map_err(|_| Error::Invalid("十六进制值超出范围".into()))
}

fn integer_range(width: usize, signed: bool) -> (i128, i128) {
    let bits = width * 8;
    if signed {
        let magnitude = 1i128 << (bits - 1);
        (-magnitude, magnitude - 1)
    } else {
        (0, (1i128 << bits) - 1)
    }
}

fn parse_integer(text: &str, width: usize, signed: bool, hex: bool) -> Result<i128> {
    let text = text.trim();
    let bits = width * 8;
    let (min, max) = integer_range(width, signed);
    let value = if !hex {
        text.parse::<i128>()
            .map_err(|_| Error::Invalid(format!("无效的整数：{text}")))?
    } else if let Some(negative) = text.strip_prefix('-') {
        if !signed {
            return Err(Error::Invalid("无符号值不能为负".into()));
        }
        let magnitude = parse_hex(negative)?;
        if magnitude > min.unsigned_abs() {
            return Err(Error::Invalid(format!("整数超出 {min} 到 {max} 的范围")));
        }
        -(magnitude as i128)
    } else if let Some(positive) = text.strip_prefix('+') {
        let magnitude = parse_hex(positive)?;
        if magnitude > max as u128 {
            return Err(Error::Invalid(format!("整数超出 {min} 到 {max} 的范围")));
        }
        magnitude as i128
    } else {
        let raw = parse_hex(text)?;
        if raw >= (1u128 << bits) {
            return Err(Error::Invalid(format!("十六进制值超出 {bits} 位范围")));
        }
        integer_from_raw(raw, width, signed)
    };
    if !(min..=max).contains(&value) {
        return Err(Error::Invalid(format!("整数超出 {min} 到 {max} 的范围")));
    }
    Ok(value)
}

fn parse_float(text: &str, kind: Kind) -> Result<f64> {
    let text = text.trim();
    let parsed = match kind {
        Kind::F32 => text.parse::<f32>().map(f64::from),
        Kind::F64 => text.parse::<f64>(),
        _ => unreachable!("only called for floating-point types"),
    }
    .map_err(|_| Error::Invalid(format!("无效的浮点数：{text}")))?;
    let magnitude = text.trim_start_matches(['+', '-']);
    if parsed.is_infinite()
        && !magnitude.eq_ignore_ascii_case("inf")
        && !magnitude.eq_ignore_ascii_case("infinity")
    {
        return Err(Error::Invalid(format!("浮点数超出 {kind} 的范围")));
    }
    Ok(parsed)
}

fn integer_from_raw(raw: u128, width: usize, signed: bool) -> i128 {
    if signed {
        let shift = 64 - width * 8;
        (((raw as u64) << shift) as i64 >> shift) as i128
    } else {
        raw as i128
    }
}

fn read_le(bytes: &[u8]) -> u128 {
    let mut array = [0; 16];
    array[..bytes.len()].copy_from_slice(bytes);
    u128::from_le_bytes(array)
}

pub(crate) fn hex_nibble(byte: u8) -> Option<u8> {
    Some(match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return None,
    })
}

fn parse_bytes(text: &str, length: usize) -> Result<Vec<u8>> {
    let mut encoded = Vec::new();
    for chunk in text.split_whitespace() {
        let (pairs, remaining) = chunk.as_bytes().as_chunks::<2>();
        if !remaining.is_empty() {
            return Err(Error::Invalid(
                "字节序列的每个字节需要两位十六进制数字".into(),
            ));
        }
        for &[high, low] in pairs {
            if encoded.len() == length {
                return Err(Error::Invalid(format!("字段需要恰好 {length} 字节")));
            }
            let high = hex_nibble(high);
            let low = hex_nibble(low);
            match (high, low) {
                (Some(high), Some(low)) => encoded.push((high << 4) | low),
                _ => return Err(Error::Invalid("字节序列中含有无效的十六进制数字".into())),
            }
        }
    }
    if encoded.len() != length {
        return Err(Error::Invalid(format!("字段需要恰好 {length} 字节")));
    }
    Ok(encoded)
}

fn format_bytes(data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len() * 3 - 1);
    for (index, byte) in data.iter().enumerate() {
        if index != 0 {
            text.push(' ');
        }
        write!(text, "{byte:02X}").expect("writing to a String cannot fail");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_variable_field_width_and_typed_input() {
        let bytes = ValueType::new(Kind::Bytes, MAX_VALUE_WIDTH).unwrap();
        assert_eq!(bytes.width(), MAX_VALUE_WIDTH);
        assert!(ValueType::new(Kind::Bytes, MAX_VALUE_WIDTH + 1).is_err());
        assert!(ValueType::new(Kind::Group, MAX_VALUE_WIDTH + 1).is_err());
        assert!(ValueType::new(Kind::Utf8, MAX_VALUE_WIDTH + 1).is_err());
        let utf16 = ValueType::new(Kind::Utf16, MAX_VALUE_WIDTH / 2).unwrap();
        assert_eq!(utf16.width(), MAX_VALUE_WIDTH);
        assert!(ValueType::new(Kind::Utf16, MAX_VALUE_WIDTH / 2 + 1).is_err());
        let oversized = " ".repeat(MAX_VALUE_TEXT_LEN + 1);
        assert!(bytes.encode(&oversized, &[], false).is_err());
        assert!(parse_address(&oversized).is_err());
    }

    #[test]
    fn parses_and_formats_integers_without_losing_precision() {
        let unsigned = ValueType::new(Kind::U64, 0).unwrap();
        let bytes = unsigned.encode("18446744073709551615", &[], false).unwrap();
        assert_eq!(bytes, [0xFF; 8]);
        assert_eq!(
            unsigned.number(&bytes).unwrap(),
            Number::Int(u64::MAX as i128)
        );
        assert_eq!(unsigned.format(&bytes, true).unwrap(), "FFFFFFFFFFFFFFFF");
        assert!(unsigned.encode("18446744073709551616", &[], false).is_err());
        assert!(unsigned.encode("-1", &[], true).is_err());

        let signed = ValueType::new(Kind::I64, usize::MAX).unwrap();
        let minimum = signed.encode("-$8000000000000000", &[], true).unwrap();
        assert_eq!(minimum, i64::MIN.to_le_bytes());
        assert_eq!(
            signed.format(&minimum, false).unwrap(),
            i64::MIN.to_string()
        );
        assert_eq!(
            signed.parse_number("FFFFFFFFFFFFFFFF", true).unwrap(),
            Number::Int(-1)
        );
        assert!(signed.parse_number("-8000000000000001", true).is_err());
        assert!(signed.parse_number("+8000000000000000", true).is_err());
        let signed = ValueType::new(Kind::I8, 0).unwrap();
        assert_eq!(signed.format(&[0xFF, 0xA2], false).unwrap(), "-1");
        assert_eq!(signed.format(&[0x01], true).unwrap(), "01");
    }

    #[test]
    fn roundtrips_float_bits_and_typed_decimal() {
        let single = ValueType::new(Kind::F32, 0).unwrap();
        let bytes = single.encode("1.234567", &[], false).unwrap();
        assert_eq!(single.format(&bytes, false).unwrap(), "1.234567");
        assert_eq!(
            single.parse_number("1.234567", false).unwrap(),
            single.number(&bytes).unwrap()
        );
        let bytes = single.encode("0x7F800042", &[], true).unwrap();
        assert_eq!(single.format(&bytes, true).unwrap(), "7F800042");
        assert!(single.encode("100000000", &[], true).is_err());
        assert!(single.encode("1e50", &[], false).is_err());
        assert!(single.encode("inf", &[], false).is_ok());
        let double = ValueType::new(Kind::F64, 0).unwrap();
        assert_eq!(
            double.encode("-0", &[], false).unwrap(),
            (-(0.0_f64)).to_le_bytes()
        );
        assert_eq!(double.format(&[0xFF; 8], true).unwrap(), "FFFFFFFFFFFFFFFF");
    }

    #[test]
    fn keeps_text_units_and_byte_fields_exact() {
        let utf8 = ValueType::new(Kind::Utf8, 5).unwrap();
        let utf16 = ValueType::new(Kind::Utf16, 4).unwrap();
        let bytes = utf8.encode("汉é", &[], false).unwrap();
        assert_eq!(utf8.format(&bytes, false).unwrap(), "汉é");
        assert!(utf8.encode("汉字", &[], false).is_err());
        let bytes = utf16.encode("汉😀", &[], false).unwrap();
        assert_eq!(bytes, [0x49, 0x6c, 0x3d, 0xd8, 0x00, 0xde, 0, 0]);
        assert_eq!(utf16.format(&bytes, false).unwrap(), "汉😀");
        assert_eq!(utf16.format(&[0; 8], false).unwrap(), "");
        assert!(utf8.format(&[0xFF; 5], false).is_err());
        assert!(utf16.format(&[0xD8; 8], false).is_err());

        let bytes = ValueType::new(Kind::Bytes, 3).unwrap();
        assert_eq!(
            bytes.encode("a1 FF04", &[], false).unwrap(),
            [0xA1, 0xFF, 4]
        );
        assert_eq!(bytes.format(&[0xA1, 0xFF, 4], false).unwrap(), "A1 FF 04");
        assert!(bytes.encode("AA B CC", &[], false).is_err());
        assert!(bytes.encode("AA BB", &[], false).is_err());
    }

    #[test]
    fn bit_edits_preserve_neighbors_across_nine_bytes() {
        let bits = ValueType::bits(7, 64).unwrap();
        let mut original = [0; 9];
        original[0] = 0x55;
        original[8] = 0x80;
        let bytes = bits.encode("0xFEDCBA9876543210", &original, true).unwrap();
        assert_eq!(bytes[0] & 0x7F, 0x55);
        assert_ne!(bytes[8] & 0x80, 0);
        assert_eq!(bits.format(&bytes, true).unwrap(), "FEDCBA9876543210");
        assert_eq!(
            bits.number(&bytes).unwrap(),
            Number::Int(0xFEDCBA9876543210)
        );
        let bits = ValueType::bits(3, 4).unwrap();
        let bytes = bits.encode("0b1001", &[0x85], false).unwrap();
        assert_eq!(bytes, [0xCD]);
        assert_eq!(bits.format(&bytes, false).unwrap(), "1001");
        assert!(bits.encode("10000", &[0x85], false).is_err());
    }

    #[test]
    fn validates_addresses_kinds_and_variable_widths() {
        assert_eq!(parse_address(" A0 ").unwrap(), 160);
        assert_eq!(parse_address("0xFFFFFFFFFFFFFFFF").unwrap(), u64::MAX);
        assert_eq!(parse_address("$00").unwrap(), 0);
        for invalid in ["", "-10", "+10", "0x", "app.exe+44", "10000000000000000"] {
            assert!(parse_address(invalid).is_err(), "{invalid}");
        }
        assert_eq!("UTF16".parse::<Kind>().unwrap().to_string(), "utf16");
        assert!(ValueType::new(Kind::Utf8, 0).is_err());
        assert!(ValueType::new(Kind::Utf16, usize::MAX).is_err());
        assert!(ValueType::bits(8, 7).is_err());
        assert!(ValueType::bits(0, 65).is_err());
    }
}
