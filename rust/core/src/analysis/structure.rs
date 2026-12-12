//! Per-field comparison and conservative layout suggestions for captured samples.

use super::{
    MAX_STRUCTURE_FIELD_BYTES, MAX_STRUCTURE_FIELDS, StructureField, StructureLayout, StructureRow,
    read_structure,
};
use crate::{Error, Kind, Result, Snapshot, ValueType, table::add_offset};
use serde::Serialize;

pub const MAX_STRUCTURE_SAMPLES: usize = 8;
pub const MAX_GUESS_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FieldMatch {
    Same,
    Different,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldComparison {
    pub offset: i64,
    pub kind: String,
    pub width: usize,
    pub state: FieldMatch,
    pub samples: Vec<StructureRow>,
}

fn validate_samples(bases: &[u64]) -> Result<()> {
    if bases.is_empty() || bases.len() > MAX_STRUCTURE_SAMPLES {
        return Err(Error::Invalid(format!(
            "请指定 1 到 {MAX_STRUCTURE_SAMPLES} 个结构基址"
        )));
    }
    Ok(())
}

/// Compute the state without allocating potentially large hexadecimal previews.
/// Including unreadable fields in a difference filter avoids silently hiding gaps.
pub fn field_match(image: &Snapshot, bases: &[u64], field: &StructureField) -> Result<FieldMatch> {
    validate_samples(bases)?;
    let ty = field.value_type;
    let width = ty.width();
    if field.name.len() > 4096 || width > MAX_STRUCTURE_FIELD_BYTES {
        return Err(Error::Invalid("结构字段过长".into()));
    }
    if ty.kind() == Kind::UnboundCustom {
        return Ok(FieldMatch::Unreadable);
    }
    let bytes =
        |base| add_offset(base, field.offset).and_then(|address| image.read(address, width));
    let Ok(first) = bytes(bases[0]) else {
        return Ok(FieldMatch::Unreadable);
    };
    let mut different = false;
    for &base in bases {
        let Ok(sample) = bytes(base) else {
            return Ok(FieldMatch::Unreadable);
        };
        if ty.kind().is_text() && ty.format(sample, false).is_err() {
            return Ok(FieldMatch::Unreadable);
        }
        if sample != first {
            different |=
                ty.kind() != Kind::Bits || ty.format(sample, false)? != ty.format(first, false)?;
        }
    }
    Ok(if different {
        FieldMatch::Different
    } else {
        FieldMatch::Same
    })
}

/// Compare one field at each base. The byte representation matters for signed zero,
/// NaN payloads and string padding. For bit fields the other bits in the byte are ignored.
pub fn compare_field(
    image: &Snapshot,
    bases: &[u64],
    field: &StructureField,
) -> Result<FieldComparison> {
    let state = field_match(image, bases, field)?;
    let width = field.value_type.width();
    let samples = bases
        .iter()
        .flat_map(|&base| read_structure(image, base, std::slice::from_ref(field)))
        .collect();
    Ok(FieldComparison {
        offset: field.offset,
        kind: field.value_type.kind().to_string(),
        width,
        state,
        samples,
    })
}

impl StructureLayout {
    pub fn compare(&self, image: &Snapshot, bases: &[u64]) -> Result<Vec<FieldComparison>> {
        validate_samples(bases)?;
        if self.fields.len() > MAX_STRUCTURE_FIELDS {
            return Err(Error::Invalid("结构字段过多".into()));
        }
        self.fields
            .iter()
            .map(|field| compare_field(image, bases, field))
            .collect()
    }

    /// Suggest a flat layout with no overlapping fields. Never dereference a pointer.
    /// All samples must contain the entire requested interval.
    pub fn suggest(image: &Snapshot, bases: &[u64], len: usize) -> Result<Self> {
        validate_samples(bases)?;
        if !(1..=MAX_GUESS_BYTES).contains(&len) {
            return Err(Error::Invalid(format!(
                "识别长度应为 1 至 {MAX_GUESS_BYTES} 个字节"
            )));
        }
        let mut samples: Vec<_> = bases
            .iter()
            .map(|&base| image.read(base, len))
            .collect::<Result<_>>()?;
        let mut offset = 0;
        let mut fields = Vec::new();
        while offset < len {
            let (mut ty, mut show_hex) = suggest_next(image, &samples, offset)?;
            if fields.len() == MAX_STRUCTURE_FIELDS - 1 && offset + ty.width() < len {
                ty = ValueType::new(Kind::Bytes, len - offset)?;
                show_hex = false;
            }
            fields.push(StructureField {
                reference: None,
                custom_name: None,
                name: format!("字段_{offset:04X}"),
                offset: offset as i64,
                value_type: ty,
                show_hex,
            });
            for bytes in &mut samples {
                *bytes = &bytes[ty.width()..];
            }
            offset += ty.width();
        }
        Ok(StructureLayout {
            name: "推测布局".to_owned(),
            fields,
        })
    }
}

fn suggest_next(image: &Snapshot, data: &[&[u8]], offset: usize) -> Result<(ValueType, bool)> {
    let remaining = data[0].len();
    if let Some(ty) = suggested_string(data[0])
        && data[1..]
            .iter()
            .all(|bytes| suggested_string(bytes) == Some(ty))
    {
        return Ok((ty, false));
    }
    if !offset.is_multiple_of(4) {
        return Ok((
            ValueType::new(Kind::Bytes, (4 - offset % 4).min(remaining))?,
            false,
        ));
    }
    if remaining >= 8
        && offset.is_multiple_of(8)
        && data.iter().all(|sample| {
            let value = u64::from_le_bytes(sample[..8].try_into().unwrap());
            value != 0 && image.offset(value).is_ok()
        })
        && image.base() > u32::MAX as u64
    {
        return Ok((ValueType::new(Kind::U64, 0)?, true));
    }
    let kind = if remaining >= 4 {
        let words = data
            .iter()
            .map(|sample| u32::from_le_bytes(sample[..4].try_into().unwrap()));
        if words
            .clone()
            .all(|bits| (1.0e-4..=1.0e7).contains(&f32::from_bits(bits).abs()))
        {
            Kind::F32
        } else if words.clone().any(|bits| (bits as i32) < 0)
            && words
                .clone()
                .all(|bits| (bits as i32).unsigned_abs() <= 1_000_000)
        {
            Kind::I32
        } else {
            Kind::U32
        }
    } else if remaining >= 2 {
        Kind::U16
    } else {
        Kind::U8
    };
    Ok((ValueType::new(kind, 0)?, false))
}

fn suggested_string(sample: &[u8]) -> Option<ValueType> {
    let bytes = &sample[..sample.len().min(256)];
    if let Some(end) = bytes.iter().position(|&byte| byte == 0)
        && let Ok(text) = std::str::from_utf8(&bytes[..end])
        && text.chars().count() >= 3
        && text.chars().all(|ch| !ch.is_control())
    {
        return ValueType::new(Kind::Utf8, end + 1).ok();
    }
    let words = bytes.as_chunks::<2>().0;
    let end = words.iter().position(|pair| *pair == [0, 0])?;
    if end < 3
        || !words[..end].iter().all(|&word| {
            let ch = u16::from_le_bytes(word);
            (32..=126).contains(&ch) || (0x4E00..=0x9FFF).contains(&ch)
        })
    {
        return None;
    }
    ValueType::new(Kind::Utf16, end + 1).ok()
}
