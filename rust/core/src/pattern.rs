use crate::value::{check_value_text_len, hex_nibble};
use crate::{Error, Kind, LegacyEncoding, MAX_VALUE_WIDTH, Result, ValueType};
use std::sync::Arc;

mod group;
use group::{GroupLayout, parse_group};

const MAX_GROUP_FIELDS: usize = 4096;

/// 编译成固定字节宽度的模式。克隆操作共享匹配条件。
#[derive(Clone, Debug)]
pub struct Pattern {
    ty: ValueType,
    parts: Arc<[Part]>,
    layout: Option<Arc<GroupLayout>>,
}

#[derive(Debug)]
struct Part {
    offset: usize,
    width: usize,
    alignment: usize,
    matcher: Matcher,
}

#[derive(Debug)]
enum Matcher {
    Exact(Vec<u8>),
    FoldedCodePage {
        width: usize,
        encoding: LegacyEncoding,
        lowercase: String,
    },
    IntRange(ValueType, i128, i128),
    FloatRange(ValueType, f64, f64),
    Masked(Vec<MaskedByte>),
    FoldedUtf8 {
        width: usize,
        lowercase: String,
    },
    FoldedUtf16 {
        width: usize,
        lowercase: String,
    },
}

#[derive(Debug)]
struct MaskedByte {
    value: u8,
    mask: u8,
}

impl Pattern {
    pub fn parse(kind: Kind, text: &str, case_sensitive: bool) -> Result<Self> {
        check_value_text_len(text)?;
        match kind {
            Kind::Bytes => {
                let bytes = parse_aob(text)?;
                let ty = ValueType::new(kind, bytes.len())?;
                Ok(Self::single(ty, masked_matcher(bytes)))
            }
            Kind::Bits => Self::parse_bits(text, 0),
            Kind::Group => parse_group(text, case_sensitive),
            Kind::Utf8 | Kind::Utf16 | Kind::CodePage(_) => {
                let (ty, matcher) = parse_text(kind, text, case_sensitive)?;
                Ok(Self::single(ty, Some(matcher)))
            }
            _ => {
                let ty = ValueType::new(kind, 0)?;
                let bytes = ty.encode(text, &[], false)?;
                Ok(Self::single(ty, Some(Matcher::Exact(bytes))))
            }
        }
    }

    /// 模式从最高位写到最低位，起始位置从首字节低位计数。
    pub fn parse_bits(text: &str, start: u8) -> Result<Self> {
        check_value_text_len(text)?;
        let text = text.trim();
        let digits = text
            .strip_prefix("0b")
            .or_else(|| text.strip_prefix("0B"))
            .unwrap_or(text);
        let mut symbols = Vec::new();
        for symbol in digits.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
            if symbols.len() == 64 {
                return Err(Error::Invalid("模式最多可包含 64 位".into()));
            }
            if !matches!(symbol, b'0' | b'1' | b'?' | b'*') {
                return Err(Error::Invalid("位模式只接受 0、1、? 和 *".into()));
            }
            symbols.push(symbol);
        }
        let ty = ValueType::bits(start, symbols.len())?;
        let mut bytes: Vec<_> = (0..ty.width())
            .map(|_| MaskedByte { value: 0, mask: 0 })
            .collect();
        for (index, symbol) in symbols.into_iter().rev().enumerate() {
            if symbol == b'0' || symbol == b'1' {
                let bit = index + usize::from(start);
                let mask = 1 << (bit % 8);
                bytes[bit / 8].mask |= mask;
                if symbol == b'1' {
                    bytes[bit / 8].value |= mask;
                }
            }
        }
        Ok(Self::single(ty, masked_matcher(bytes)))
    }

    pub fn block_alignment(&self) -> Option<u64> {
        self.layout.as_ref().and_then(|layout| layout.alignment)
    }

    pub fn ty(&self) -> ValueType {
        self.ty
    }

    pub fn matches(&self, bytes: &[u8]) -> bool {
        let Some(bytes) = bytes.get(..self.ty.width()) else {
            return false;
        };
        if let Some(layout) = &self.layout
            && let Some(aligned) = layout.unordered
        {
            return group::positions(&self.parts, bytes, aligned).is_some();
        }
        self.parts
            .iter()
            .all(|part| part.matcher.matches(&bytes[part.offset..]))
    }

    fn single(ty: ValueType, matcher: Option<Matcher>) -> Self {
        let parts: Arc<[Part]> = match matcher {
            Some(matcher) => Arc::new([Part {
                offset: 0,
                width: ty.width(),
                alignment: 1,
                matcher,
            }]),
            None => Arc::new([]),
        };
        Self {
            ty,
            parts,
            layout: None,
        }
    }
}

impl Matcher {
    fn matches(&self, bytes: &[u8]) -> bool {
        match self {
            Self::IntRange(ty, min, max) => {
                matches!(ty.number(bytes),Ok(crate::Number::Int(n)) if (*min..=*max).contains(&n))
            }
            Self::FloatRange(ty, min, max) => {
                matches!(ty.number(bytes),Ok(crate::Number::Float(n)) if (*min..=*max).contains(&n))
            }
            Self::Exact(expected) => bytes[..expected.len()] == expected[..],
            Self::Masked(expected) => bytes
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual & expected.mask == expected.value),
            Self::FoldedCodePage {
                width,
                encoding,
                lowercase,
            } => encoding.decode(&bytes[..*width]).is_some_and(|text| {
                text.chars()
                    .flat_map(char::to_lowercase)
                    .eq(lowercase.chars())
            }),
            Self::FoldedUtf8 { width, lowercase } => std::str::from_utf8(&bytes[..*width])
                .is_ok_and(|text| {
                    text.chars()
                        .flat_map(char::to_lowercase)
                        .eq(lowercase.chars())
                }),
            Self::FoldedUtf16 { width, lowercase } => {
                let units = bytes[..*width]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes);
                let mut expected = lowercase.chars();
                for decoded in char::decode_utf16(units) {
                    let Ok(decoded) = decoded else {
                        return false;
                    };
                    if !decoded.to_lowercase().all(|ch| Some(ch) == expected.next()) {
                        return false;
                    }
                }
                expected.next().is_none()
            }
        }
    }
}

fn parse_text(kind: Kind, text: &str, case_sensitive: bool) -> Result<(ValueType, Matcher)> {
    if let Kind::CodePage(encoding) = kind {
        let bytes = encoding.encode(text)?;
        let width = bytes.len();
        let ty = ValueType::new(kind, width)?;
        let matcher = if case_sensitive {
            Matcher::Exact(bytes)
        } else {
            Matcher::FoldedCodePage {
                width,
                encoding,
                lowercase: text.chars().flat_map(char::to_lowercase).collect(),
            }
        };
        return Ok((ty, matcher));
    }
    let len = if kind == Kind::Utf8 {
        text.len()
    } else {
        text.encode_utf16().count()
    };
    let ty = ValueType::new(kind, len)?;
    let matcher = if case_sensitive {
        Matcher::Exact(ty.encode(text, &[], false)?)
    } else {
        let lowercase = text.chars().flat_map(char::to_lowercase).collect();
        let width = ty.width();
        if kind == Kind::Utf8 {
            Matcher::FoldedUtf8 { width, lowercase }
        } else {
            Matcher::FoldedUtf16 { width, lowercase }
        }
    };
    Ok((ty, matcher))
}

fn masked_matcher(bytes: Vec<MaskedByte>) -> Option<Matcher> {
    if bytes.iter().all(|byte| byte.mask == u8::MAX) {
        Some(Matcher::Exact(
            bytes.into_iter().map(|byte| byte.value).collect(),
        ))
    } else if bytes.iter().any(|byte| byte.mask != 0) {
        Some(Matcher::Masked(bytes))
    } else {
        None
    }
}

fn parse_aob(text: &str) -> Result<Vec<MaskedByte>> {
    let mut bytes = Vec::new();
    for chunk in text
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|s| !s.is_empty())
    {
        let chunk = chunk
            .strip_prefix("0x")
            .or_else(|| chunk.strip_prefix("0X"))
            .unwrap_or(chunk);
        if chunk.is_empty() {
            return Err(Error::Invalid("缺少十六进制字节".into()));
        }
        let mut digits = chunk.as_bytes();
        while let [first, rest @ ..] = digits {
            if bytes.len() == MAX_VALUE_WIDTH {
                return Err(Error::Invalid("字节模式不可超过 1 MiB".into()));
            }
            if *first == b'*' || (matches!(*first, b'?' | b'x' | b'X') && rest.is_empty()) {
                bytes.push(MaskedByte { value: 0, mask: 0 });
                digits = rest;
            } else {
                let [second, remaining @ ..] = rest else {
                    return Err(Error::Invalid(
                        "字节模式中的十六进制数字需要成对出现".into(),
                    ));
                };
                let (high, high_mask) = masked_nibble(*first)?;
                let (low, low_mask) = masked_nibble(*second)?;
                bytes.push(MaskedByte {
                    value: (high << 4) | low,
                    mask: (high_mask << 4) | low_mask,
                });
                digits = remaining;
            }
        }
    }
    Ok(bytes)
}

fn masked_nibble(digit: u8) -> Result<(u8, u8)> {
    if matches!(digit, b'?' | b'x' | b'X') {
        Ok((0, 0))
    } else {
        hex_nibble(digit)
            .map(|value| (value, 0x0F))
            .ok_or_else(|| Error::Invalid("字节模式含无效字符".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_pattern_input_width_and_group_fields() {
        let width_limit = format!("w:{MAX_VALUE_WIDTH}");
        let wildcard = Pattern::parse(Kind::Group, &width_limit, true).unwrap();
        assert_eq!(wildcard.ty().width(), MAX_VALUE_WIDTH);
        assert!(wildcard.parts.is_empty());
        let over_width = format!("{width_limit} w:1");
        assert!(Pattern::parse(Kind::Group, &over_width, true).is_err());
        let valid_fields = "w:1 ".repeat(MAX_GROUP_FIELDS);
        assert!(Pattern::parse(Kind::Group, &valid_fields, true).is_ok());
        assert!(Pattern::parse(Kind::Group, &(valid_fields + "w:1"), true).is_err());
        let oversized = " ".repeat(crate::value::MAX_VALUE_TEXT_LEN + 1);
        assert!(Pattern::parse(Kind::Utf8, &oversized, false).is_err());
        assert!(Pattern::parse_bits(&oversized, 0).is_err());
        let aob = "*".repeat(MAX_VALUE_WIDTH + 1);
        assert!(Pattern::parse(Kind::Bytes, &aob, false).is_err());
    }

    #[test]
    fn accepts_empty_numeric_group_fields_as_wildcards() {
        let pattern = Pattern::parse(Kind::Group, "4: 2:5", true).unwrap();
        assert_eq!(pattern.ty().width(), 6);
        assert!(pattern.matches(&[0xAB, 0xCD, 0xEF, 0x01, 5, 0]));
        assert!(!pattern.matches(&[0xAB, 0xCD, 0xEF, 0x01, 5, 1]));
    }

    #[test]
    fn compiles_compact_any_byte_and_nibble_wildcards() {
        let pattern = Pattern::parse(Kind::Bytes, "DEA? ?F* ?? 00", true).unwrap();
        assert_eq!(pattern.ty().width(), 6);
        assert!(pattern.matches(&[0xDE, 0xA9, 0xFF, 0x07, 0x81, 0x00, 0x09]));
        assert!(!pattern.matches(&[0xDE, 0xA9, 0xFF, 0x07, 0x81]));
        assert!(!pattern.matches(&[0xDE, 0x99, 0xFF, 0x07, 0x81, 0]));
        assert!(!pattern.matches(&[0xDE, 0xA9, 0xF0, 0x07, 0x81, 0]));
        assert!(
            Pattern::parse(Kind::Bytes, "?", true)
                .unwrap()
                .matches(&[73])
        );
        assert!(Pattern::parse(Kind::Bytes, "DE AD B", true).is_err());
        assert!(Pattern::parse(Kind::Bytes, "Aé", true).is_err());
        assert!(Pattern::parse(Kind::Bytes, " ", true).is_err());
    }

    #[test]
    fn compares_utf8_and_utf16_at_their_declared_widths() {
        for kind in [Kind::Utf8, Kind::Utf16] {
            let pattern = Pattern::parse(kind, "É汉😀", false).unwrap();
            let lower = pattern.ty().encode("é汉😀", &[], false).unwrap();
            assert!(pattern.matches(&lower));
            assert!(!pattern.matches(&lower[1..]));
            assert!(!Pattern::parse(kind, "É汉😀", true).unwrap().matches(&lower));
            assert!(Pattern::parse(kind, "", true).is_err());
        }
        let pattern = Pattern::parse(Kind::Utf8, " A ", false).unwrap();
        assert!(pattern.matches(b" a "));
    }

    #[test]
    fn applies_bit_masks_in_display_order() {
        let pattern = Pattern::parse_bits("0b10?1", 6).unwrap();
        assert_eq!(pattern.ty().width(), 2);
        assert_eq!(pattern.ty().bit_start(), 6);
        assert!(pattern.matches(&[0xC9, 0xFE]));
        assert!(pattern.matches(&[0x49, 0xFE]));
        assert!(!pattern.matches(&[0x09, 0xFE]));
        assert!(!pattern.matches(&[0x49, 0xFD]));
        assert!(!pattern.matches(&[0x49]));
        assert!(Pattern::parse_bits("2", 0).is_err());
        assert!(Pattern::parse_bits("1", 8).is_err());
    }

    #[test]
    fn parses_ordered_groups_with_wildcards_and_text() {
        let pattern = Pattern::parse(
            Kind::Group,
            "4:100 2:* F:1.25 w:2 s:'A test' su:文 1:-1",
            false,
        )
        .unwrap();
        let mut data = Vec::new();
        data.extend(100u32.to_le_bytes());
        data.extend([0x33, 0x44]);
        data.extend(1.25_f32.to_le_bytes());
        data.extend([0x88, 0x99]);
        data.extend(b"a test");
        data.extend(("文".encode_utf16().next().unwrap()).to_le_bytes());
        data.push(0xFF);
        assert_eq!(pattern.ty().width(), data.len());
        assert!(pattern.matches(&data));
        data[12] = b'b';
        assert!(!pattern.matches(&data));
        assert!(
            Pattern::parse(Kind::Group, "4:0xFFFFFFFF", true)
                .unwrap()
                .matches(&[0xFF; 4])
        );
        assert!(
            Pattern::parse(Kind::Group, "w:1", true)
                .unwrap()
                .matches(&[0])
        );
        for invalid in [
            "",
            "4",
            "w:0",
            "w:-1",
            "w:999999999999",
            "4:4294967296",
            "s:'unfinished",
            "s:'a'1:2",
        ] {
            assert!(
                Pattern::parse(Kind::Group, invalid, true).is_err(),
                "{invalid}"
            );
        }
    }
}
