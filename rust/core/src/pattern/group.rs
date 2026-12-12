use super::*;
use crate::Number;
fn next_group_field<'a>(text: &mut &'a str) -> Result<Option<(&'a str, &'a str, bool)>> {
    let remainder = text.trim_start();
    if remainder.is_empty() {
        return Ok(None);
    }
    let (tag, value) = remainder
        .split_once(':')
        .ok_or_else(|| Error::Invalid("分组字段需要使用 类型:值".into()))?;
    if tag.is_empty() || tag.contains(char::is_whitespace) {
        return Err(Error::Invalid("无效的分组字段类型".into()));
    }
    // A decimal scale adds a second colon, e.g. i32be:2rp:-1.25..2.
    let (tag, value) = if tag.parse::<crate::NumericFormat>().is_ok()
        && let Some(index) = value.bytes().take(5).position(|c| c == b':')
        && !value[..index].contains(char::is_whitespace)
    {
        (&remainder[..tag.len() + 1 + index], &value[index + 1..])
    } else {
        (tag, value)
    };
    if let Some(quote @ ('\'' | '"')) = value.chars().next() {
        let (value, remaining) = value[1..]
            .split_once(quote)
            .ok_or_else(|| Error::Invalid("分组文本字段缺少结束引号".into()))?;
        if remaining.starts_with(|ch: char| !ch.is_whitespace()) {
            return Err(Error::Invalid("分组字段之间需要空格".into()));
        }
        *text = remaining;
        Ok(Some((tag, value, true)))
    } else {
        let end = value.find(char::is_whitespace).unwrap_or(value.len());
        *text = &value[end..];
        Ok(Some((tag, &value[..end], false)))
    }
}

fn group_number_type(tag: &str, value: &str) -> Result<ValueType> {
    let signed = value.starts_with('-');
    let kind = match (tag, signed) {
        ("1", false) => Kind::U8,
        ("1", true) => Kind::I8,
        ("2", false) => Kind::U16,
        ("2", true) => Kind::I16,
        ("4", false) => Kind::U32,
        ("4", true) => Kind::I32,
        ("8", false) => Kind::U64,
        ("8", true) => Kind::I64,
        ("f", _) => Kind::F32,
        ("d", _) => Kind::F64,
        _ => Kind::Custom(tag.parse()?),
    };
    ValueType::new(kind, 0)
}

// Keep unordered matching deterministic and bounded. It mirrors CE's
// left-to-right assignment of each field to its first unused starting offset.
const MAX_UNORDERED_FIELDS: usize = 64;
const MAX_UNORDERED_BYTES: usize = 4096;

#[derive(Debug)]
pub(super) struct GroupLayout {
    pub(super) alignment: Option<u64>,
    pub(super) unordered: Option<bool>,
    picks: Vec<Pick>,
    source: String,
    case_sensitive: bool,
}

#[derive(Debug)]
struct Pick {
    index: usize,
    offset: usize,
    ty: ValueType,
    explicit: bool,
}

impl Pattern {
    pub(crate) fn group_source(&self) -> Option<(&str, bool)> {
        self.layout
            .as_ref()
            .map(|layout| (layout.source.as_str(), layout.case_sensitive))
    }

    /// Determine the typed subfields to put in a watch table. In ordered
    /// groups offsets are fixed even if the corresponding values have since
    /// changed. An unordered group must still match to resolve its positions.
    pub fn selected_fields(&self, bytes: &[u8]) -> Option<Vec<(usize, ValueType)>> {
        let layout = self.layout.as_ref()?;
        let bytes = bytes.get(..self.ty.width())?;
        let offsets = if let Some(aligned) = layout.unordered {
            Some(positions(&self.parts, bytes, aligned)?)
        } else {
            None
        };
        Some(
            layout
                .picks
                .iter()
                .map(|pick| {
                    let offset = offsets
                        .as_ref()
                        .map_or(pick.offset, |positions| positions[pick.index] as usize);
                    (offset, pick.ty)
                })
                .collect(),
        )
    }
}

pub(super) fn positions(
    parts: &[Part],
    bytes: &[u8],
    aligned: bool,
) -> Option<[u16; MAX_UNORDERED_FIELDS]> {
    let mut found = [0u16; MAX_UNORDERED_FIELDS];
    let mut used = [0u64; MAX_UNORDERED_BYTES / 64];
    for (index, part) in parts.iter().enumerate() {
        let last = bytes.len().checked_sub(part.width)?;
        let step = if aligned { part.alignment } else { 1 };
        let offset = (0..=last).step_by(step).find(|&offset| {
            used[offset / 64] & (1 << (offset % 64)) == 0 && part.matcher.matches(&bytes[offset..])
        })?;
        used[offset / 64] |= 1 << (offset % 64);
        found[index] = offset as u16;
    }
    (used[0] & 1 == 1).then_some(found)
}

pub(super) fn parse_group(source: &str, case_sensitive: bool) -> Result<Pattern> {
    let mut text = source;
    let mut width = 0usize;
    let mut count = 0;
    let mut parts = Vec::new();
    let mut picks = Vec::new();
    let mut alignment = None;
    let mut size = None;
    let mut unordered = None;
    while let Some((tag, value, quoted)) = next_group_field(&mut text)? {
        let tag = tag.to_ascii_lowercase();
        match tag.as_str() {
            "ba" if !quoted && alignment.is_none() => {
                alignment = Some(
                    value
                        .parse::<u64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| Error::Invalid("BA 需要正整数对齐倍数".into()))?,
                );
                continue;
            }
            "bs" if !quoted && size.is_none() => {
                size = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::Invalid("BS 需要块字节数".into()))?,
                );
                continue;
            }
            "ooo" if !quoted && unordered.is_none() => {
                unordered = Some(match value.to_ascii_uppercase().as_str() {
                    "A" => true,
                    "U" => false,
                    _ => {
                        return Err(Error::Invalid(
                            "OOO 应为 A（按类型对齐）或 U（任意字节）".into(),
                        ));
                    }
                });
                continue;
            }
            _ => {}
        }
        if count == MAX_GROUP_FIELDS {
            return Err(Error::Invalid(format!(
                "分组模式最多包含 {MAX_GROUP_FIELDS} 个字段"
            )));
        }
        count += 1;
        let (ty, matcher, pick) = field(&tag, value, quoted, case_sensitive)?;
        if tag != "w" {
            picks.push(Pick {
                index: parts.len(),
                offset: width,
                ty,
                explicit: pick,
            });
        }
        if let Some(matcher) = matcher {
            let alignment = match ty.kind() {
                Kind::Utf16 => 2,
                kind if kind.is_numeric() => ty.width().min(4),
                _ => 1,
            };
            parts.push(Part {
                offset: width,
                width: ty.width(),
                alignment,
                matcher,
            });
        }
        width = width
            .checked_add(ty.width())
            .filter(|w| *w <= MAX_VALUE_WIDTH)
            .ok_or_else(|| Error::Invalid("分组模式不可超过 1 MiB".into()))?;
    }
    let size = size.unwrap_or(width);
    if count == 0 || size < width || size > MAX_VALUE_WIDTH {
        return Err(Error::Invalid(
            "分组需要至少一个字段，块大小应容纳所有字段且不超过 1 MiB".into(),
        ));
    }
    if unordered.is_some() {
        if count != parts.len() {
            return Err(Error::Invalid("无序分组不接受通配或空字段".into()));
        }
        if size > MAX_UNORDERED_BYTES || count > MAX_UNORDERED_FIELDS || size * count > 65536 {
            return Err(Error::Invalid(
                "无序分组最多 4096 字节、64 个字段，两者乘积不超过 65536".into(),
            ));
        }
    }
    if picks.iter().any(|pick| pick.explicit) {
        picks.retain(|pick| pick.explicit);
    }
    Ok(Pattern {
        ty: ValueType::new(Kind::Group, size)?,
        parts: parts.into(),
        layout: Some(Arc::new(GroupLayout {
            alignment,
            unordered,
            picks,
            source: source.to_owned(),
            case_sensitive,
        })),
    })
}

fn field(
    tag: &str,
    value: &str,
    quoted: bool,
    case_sensitive: bool,
) -> Result<(ValueType, Option<Matcher>, bool)> {
    if tag.len() >= 3
        && let Ok(encoding) = tag
            .strip_suffix('p')
            .unwrap_or(tag)
            .parse::<LegacyEncoding>()
    {
        let (ty, matcher) = parse_text(Kind::CodePage(encoding), value, case_sensitive)?;
        return Ok((ty, Some(matcher), tag.ends_with('p')));
    }
    let numeric = tag.trim_end_matches(['p', 'r']);
    let custom = numeric.parse::<crate::NumericFormat>().is_ok();
    let prefix = if custom {
        numeric
    } else if tag.starts_with("su") {
        "su"
    } else {
        tag.get(..1).unwrap_or_default()
    };
    let (range, pick) = match &tag[prefix.len()..] {
        "" => (false, false),
        "p" => (false, true),
        "r" => (true, false),
        "rp" | "pr" => (true, true),
        _ => return Err(Error::Invalid(format!("不支持的分组字段：{tag}"))),
    };
    let (ty, matcher) = match prefix {
        "w" if !quoted && !range && !pick => {
            let length = value
                .parse::<usize>()
                .ok()
                .filter(|&length| length > 0)
                .ok_or_else(|| Error::Invalid("分组模式的 w 字段需要正数长度".into()))?;
            (ValueType::new(Kind::Bytes, length)?, None)
        }
        "s" | "su" if !range => {
            let kind = if prefix == "s" {
                Kind::Utf8
            } else {
                Kind::Utf16
            };
            let (ty, matcher) = parse_text(kind, value, case_sensitive)?;
            (ty, Some(matcher))
        }
        "b" if !range => {
            let masked = parse_aob(value)?;
            (
                ValueType::new(Kind::Bytes, masked.len())?,
                masked_matcher(masked),
            )
        }
        _ if !quoted && (custom || matches!(prefix, "1" | "2" | "4" | "8" | "f" | "d")) => {
            if range {
                let (ty, matcher) = numeric_range(prefix, value)?;
                (ty, Some(matcher))
            } else {
                let ty = group_number_type(prefix, value)?;
                let matcher = if matches!(value, "" | "*" | "?" | "??") {
                    None
                } else {
                    Some(Matcher::Exact(ty.encode(value, &[], is_hex(value))?))
                };
                (ty, matcher)
            }
        }
        _ => return Err(Error::Invalid(format!("不支持的分组字段：{tag}"))),
    };
    Ok((ty, matcher, pick))
}

fn is_hex(value: &str) -> bool {
    let magnitude = value.trim_start_matches(['+', '-']);
    magnitude.starts_with("0x") || magnitude.starts_with("0X") || magnitude.starts_with('$')
}

fn numeric_range(prefix: &str, value: &str) -> Result<(ValueType, Matcher)> {
    let float = prefix == "d" || prefix.starts_with('f');
    let (low, high) = value
        .split_once("..")
        .or_else(|| {
            let index = value
                .match_indices('-')
                .map(|(index, _)| index)
                .find(|&i| i > 0 && !(float && matches!(value.as_bytes()[i - 1], b'e' | b'E')))?;
            Some((&value[..index], &value[index + 1..]))
        })
        .ok_or_else(|| Error::Invalid("范围需给出两个端点，如 4r:-3-5".into()))?;
    let ty = group_number_type(prefix, if high.starts_with('-') { high } else { low })?;
    let a = ty.parse_number(low, is_hex(low))?;
    let b = ty.parse_number(high, is_hex(high))?;
    let matcher = match (a, b) {
        (Number::Int(a), Number::Int(b)) => Matcher::IntRange(ty, a.min(b), a.max(b)),
        (Number::Float(a), Number::Float(b)) if a.is_finite() && b.is_finite() => {
            Matcher::FloatRange(ty, a.min(b), a.max(b))
        }
        _ => return Err(Error::Invalid("分组范围要求有限的数值".into())),
    };
    Ok((ty, matcher))
}
