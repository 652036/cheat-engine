use super::candidates::{HitBuilder, Hits, Indices};
use super::{Alignment, FloatMode, Grid, Mode, Progress, Query, RangeSpec};
use crate::Snapshot;
use crate::{Error, Kind, Number, Pattern, Result, ValueType, parse_address};

mod numeric;
pub(super) use numeric::MixedOperands;

pub(super) enum Matcher {
    Negated(Box<Self>),
    All,
    None,
    Bytes(Box<[u8]>),
    Pattern(Pattern),
    Equality { ty: ValueType, same: bool },
    Integer(IntegerMatch),
    Float(FloatMatch),
}

impl Matcher {
    pub(super) fn compile(query: &Query, previous: Option<ValueType>) -> Result<(ValueType, Self)> {
        if previous.is_none()
            && !matches!(
                query.mode,
                Mode::Unknown | Mode::Exact | Mode::Between | Mode::Greater | Mode::Less
            )
        {
            return Err(Error::Invalid("此扫描模式需要已有的扫描结果".into()));
        }
        if previous.is_some_and(|ty| ty.kind() != query.kind) {
            return Err(Error::Invalid("再次扫描必须保留原有的数据类型".into()));
        }
        if query.percentage
            && (previous.is_none()
                || !query.kind.is_numeric()
                || !matches!(
                    query.mode,
                    Mode::Between | Mode::IncreasedBy | Mode::DecreasedBy
                ))
        {
            return Err(Error::Invalid("百分比扫描需要已有的数值扫描基准".into()));
        }
        let kind = query.kind;
        if query.mode == Mode::Exact && !kind.is_numeric() {
            let pattern = match kind {
                Kind::Bits => Pattern::parse_bits(&query.value, query.bit_start)?,
                _ => Pattern::parse(kind, &query.value, query.case_sensitive)?,
            };
            let ty = pattern.ty();
            if previous.is_some_and(|previous| previous != ty) {
                return Err(Error::Invalid(
                    "再次扫描必须保留原有的值宽度和起始位".into(),
                ));
            }
            return Ok((ty, Self::Pattern(pattern)));
        }
        let ty = if let Some(ty) = previous {
            ty
        } else if kind == Kind::Bits {
            ValueType::bits(query.bit_start, query.value_len)?
        } else {
            ValueType::new(kind, query.value_len)?
        };
        let matcher = match query.mode {
            Mode::Unknown | Mode::Refresh => Self::All,
            Mode::Exact if kind.is_int() || kind.is_float() && query.hex => {
                Self::Bytes(ty.encode(&query.value, &[], query.hex)?.into_boxed_slice())
            }
            Mode::Changed | Mode::Unchanged if !kind.is_float() => Self::Equality {
                ty,
                same: query.mode == Mode::Unchanged,
            },
            _ if kind.is_int() => Self::Integer(IntegerMatch::compile(ty, query)?),
            _ if kind.is_float() => Self::Float(FloatMatch::compile(ty, query)?),
            _ => return Err(Error::Invalid("此比较方式需要数值类型".into())),
        };
        Ok((ty, matcher))
    }

    pub(super) fn inverted(self, inverse: bool) -> Self {
        if !inverse {
            return self;
        }
        match self {
            Self::All => Self::None,
            Self::None => Self::All,
            Self::Negated(inner) => *inner,
            matcher => Self::Negated(Box::new(matcher)),
        }
    }

    fn parts(&self) -> (&Self, bool) {
        match self {
            Self::Negated(inner) => (inner, true),
            _ => (self, false),
        }
    }

    pub(super) fn group(&self) -> Option<&Pattern> {
        match self {
            Self::Pattern(pattern) if pattern.ty().kind() == Kind::Group => Some(pattern),
            _ => None,
        }
    }

    fn block_alignment(&self) -> Option<u64> {
        if let Self::Pattern(pattern) = self {
            pattern.block_alignment()
        } else {
            None
        }
    }

    pub(super) fn adjusted_range(&self, range: &RangeSpec) -> Result<RangeSpec> {
        let Some(block) = self.block_alignment() else {
            return Ok(range.clone());
        };
        let mut range = range.clone();
        range.alignment = match &range.alignment {
            Alignment::Any => Alignment::Multiple(block),
            Alignment::Multiple(step) if *step > 0 => {
                let (mut a, mut b) = (*step, block);
                while b != 0 {
                    (a, b) = (b, a % b);
                }
                let combined = (step / a)
                    .checked_mul(block)
                    .ok_or_else(|| Error::Invalid("分组对齐与地址倍数的最小公倍数过大".into()))?;
                Alignment::Multiple(combined)
            }
            Alignment::Suffix(_) if block == 1 => return Ok(range),
            Alignment::Suffix(_) => {
                return Err(Error::Invalid(
                    "指定 BA 分组对齐时不能同时指定地址后缀".into(),
                ));
            }
            Alignment::Multiple(_) => return Err(Error::Invalid("对齐倍数必须大于零".into())),
        };
        Ok(range)
    }

    pub(super) fn validate_previous_alignment(&self, grid: Grid, image: &Snapshot) -> Result<()> {
        if let Some(block) = self.block_alignment()
            && grid.count > 0
            && (!(image.base() + grid.first as u64).is_multiple_of(block)
                || (grid.count > 1 && !grid.stride.is_multiple_of(block)))
        {
            return Err(Error::Invalid("再次扫描的 BA 对齐与初次扫描不符".into()));
        }
        Ok(())
    }

    pub(super) fn keeps_all(&self) -> bool {
        matches!(self, Self::All)
    }

    pub(super) fn drops_all(&self) -> bool {
        matches!(self, Self::None)
    }

    pub(super) fn equality(&self) -> Option<(ValueType, bool)> {
        let (matcher, inverse) = self.parts();
        match matcher {
            Self::Equality { ty, same } => Some((*ty, *same != inverse)),
            _ => None,
        }
    }

    pub(super) fn byte_needle(&self) -> Option<(u8, bool)> {
        let (matcher, inverse) = self.parts();
        match matcher {
            Self::Bytes(bytes) if bytes.len() == 1 => Some((bytes[0], inverse)),
            _ => None,
        }
    }

    pub(super) fn filter_tile(
        &self,
        indices: Indices<'_>,
        capacity: usize,
        byte_offset: impl Fn(usize) -> usize,
        image: &[u8],
        baseline: &[u8],
        progress: &Progress,
    ) -> Result<Hits> {
        let (matcher, inverse) = self.parts();
        let compared_width = match matcher {
            Self::Bytes(bytes) => bytes.len(),
            Self::Pattern(pattern) => pattern.ty().width(),
            Self::Equality { ty, .. } => ty.width(),
            _ => 8,
        };
        let filter = TileFilter {
            indices,
            capacity,
            byte_offset,
            progress,
            check_interval: (1024 * 1024 / compared_width).clamp(1, 2048),
            inverse,
        };
        match matcher {
            Self::Negated(_) | Self::All | Self::None => {
                unreachable!("these modes do not inspect individual candidates")
            }
            Self::Bytes(needle) if needle.len() == 1 => {
                let value = needle[0];
                filter.run(|offset| image[offset] == value)
            }
            Self::Bytes(needle) => filter.run(|offset| image[offset..].starts_with(needle)),
            Self::Pattern(pattern) => {
                let width = pattern.ty().width();
                filter.run(|offset| pattern.matches(&image[offset..offset + width]))
            }
            Self::Equality { ty, same } => filter.run(|offset| {
                let end = offset + ty.width();
                let current = &image[offset..end];
                let old = &baseline[offset..end];
                let equal = if ty.kind() == Kind::Bits {
                    equal_bits(current, old, *ty)
                } else {
                    current == old
                };
                equal == *same
            }),
            Self::Integer(matcher) => {
                filter.run(|offset| matcher.matches(&image[offset..], &baseline[offset..]))
            }
            Self::Float(matcher) => {
                filter.run(|offset| matcher.matches(&image[offset..], &baseline[offset..]))
            }
        }
    }
}

/// Exact byte scans on contiguous candidates can collect a whole bitmap word
/// at a time, including zero-hit words and runs with every byte matching.
pub(super) fn filter_byte_prefix(
    input: &[u8],
    capacity: usize,
    value: u8,
    inverse: bool,
    progress: &Progress,
) -> Result<Hits> {
    const WORD_BYTES: usize = u64::BITS as usize;
    const BLOCK: usize = 2048;
    let mut collector = HitBuilder::new(capacity);
    for (block_index, block) in input.chunks(BLOCK).enumerate() {
        progress.check()?;
        let first_word = block_index * (BLOCK / WORD_BYTES);
        for (index, word) in block.chunks(WORD_BYTES).enumerate() {
            let mask = word.iter().rev().fold(0u64, |mask, &byte| {
                (mask << 1) | u64::from((byte == value) != inverse)
            });
            collector.push_word(first_word + index, mask);
        }
        progress.advance(block.len());
    }
    Ok(collector.finish())
}

/// Compare equal-width byte lanes in word-sized batches. Unchanged blocks
/// need one bulk comparison and no per-byte predicate or rank insertion.
pub(super) fn filter_equal_prefix(
    input: &[u8],
    old: &[u8],
    capacity: usize,
    same: bool,
    progress: &Progress,
) -> Result<Hits> {
    const BLOCK: usize = 2048;
    const WORD: usize = u64::BITS as usize;
    let mut collector = HitBuilder::new(capacity);
    for (block_index, (block, baseline)) in input.chunks(BLOCK).zip(old.chunks(BLOCK)).enumerate() {
        progress.check()?;
        let first_word = block_index * (BLOCK / WORD);
        for (index, (current, before)) in block.chunks(WORD).zip(baseline.chunks(WORD)).enumerate()
        {
            let mask = if current == before {
                if same {
                    u64::MAX >> (WORD - current.len())
                } else {
                    0
                }
            } else {
                current.iter().zip(before).rev().fold(0u64, |mask, (a, b)| {
                    (mask << 1) | u64::from((a == b) == same)
                })
            };
            collector.push_word(first_word + index, mask);
        }
        progress.advance(block.len());
    }
    Ok(collector.finish())
}

struct TileFilter<'a, F> {
    indices: Indices<'a>,
    capacity: usize,
    byte_offset: F,
    progress: &'a Progress,
    check_interval: usize,
    inverse: bool,
}

impl<F: Fn(usize) -> usize> TileFilter<'_, F> {
    fn run(self, compare: impl Fn(usize) -> bool) -> Result<Hits> {
        let mut collector = HitBuilder::new(self.capacity);
        let mut pending = 0;
        self.progress.check()?;
        self.indices.try_each(|index| {
            if compare((self.byte_offset)(index)) != self.inverse {
                collector.push(index);
            }
            pending += 1;
            if pending == self.check_interval {
                self.progress.advance(pending);
                pending = 0;
                self.progress.check()?;
            }
            Ok(())
        })?;
        self.progress.advance(pending);
        Ok(collector.finish())
    }
}

fn equal_bits(current: &[u8], old: &[u8], ty: ValueType) -> bool {
    let first = u8::MAX << ty.bit_start();
    let last_bit = (usize::from(ty.bit_start()) + ty.len() - 1) % 8;
    let last = u8::MAX >> (7 - last_bit);
    match current.len() {
        1 => (current[0] ^ old[0]) & (first & last) == 0,
        len => {
            (current[0] ^ old[0]) & first == 0
                && (current[len - 1] ^ old[len - 1]) & last == 0
                && current[1..len - 1] == old[1..len - 1]
        }
    }
}

fn int_value(ty: ValueType, input: &str, hex: bool) -> Result<i128> {
    match ty.parse_number(input, hex)? {
        Number::Int(value) => Ok(value),
        Number::Float(_) => Err(Error::Invalid("需要整数类型".into())),
    }
}

fn float_value(ty: ValueType, input: &str, hex: bool) -> Result<f64> {
    match ty.parse_number(input, hex)? {
        Number::Float(value) if value.is_finite() => Ok(value),
        _ => Err(Error::Invalid("需要有限的浮点数值".into())),
    }
}

pub(super) struct IntegerMatch {
    decode: fn(&[u8]) -> i128,
    compare: Compare<i128>,
}

impl IntegerMatch {
    fn with_compare(ty: ValueType, compare: Compare<i128>) -> Result<Self> {
        // Decode each fixed-width type using its native signedness, with a wider
        // intermediate so all 64-bit integers and their deltas are exact.
        let decode: fn(&[u8]) -> i128 = match (ty.kind().storage_kind(), ty.kind().is_big_endian())
        {
            (Kind::U8, _) => |b| i128::from(b[0]),
            (Kind::I8, _) => |b| i128::from(i8::from_le_bytes([b[0]])),
            (Kind::U16, false) => |b| i128::from(u16::from_le_bytes(b[..2].try_into().unwrap())),
            (Kind::U16, true) => |b| i128::from(u16::from_be_bytes(b[..2].try_into().unwrap())),
            (Kind::U32, false) => |b| i128::from(u32::from_le_bytes(b[..4].try_into().unwrap())),
            (Kind::U32, true) => |b| i128::from(u32::from_be_bytes(b[..4].try_into().unwrap())),
            (Kind::U64, false) => |b| i128::from(u64::from_le_bytes(b[..8].try_into().unwrap())),
            (Kind::U64, true) => |b| i128::from(u64::from_be_bytes(b[..8].try_into().unwrap())),
            (Kind::I16, false) => |b| i128::from(i16::from_le_bytes(b[..2].try_into().unwrap())),
            (Kind::I16, true) => |b| i128::from(i16::from_be_bytes(b[..2].try_into().unwrap())),
            (Kind::I32, false) => |b| i128::from(i32::from_le_bytes(b[..4].try_into().unwrap())),
            (Kind::I32, true) => |b| i128::from(i32::from_be_bytes(b[..4].try_into().unwrap())),
            (Kind::I64, false) => |b| i128::from(i64::from_le_bytes(b[..8].try_into().unwrap())),
            (Kind::I64, true) => |b| i128::from(i64::from_be_bytes(b[..8].try_into().unwrap())),
            _ => return Err(Error::Invalid("需要整数类型".into())),
        };
        Ok(Self { decode, compare })
    }

    fn compile(ty: ValueType, query: &Query) -> Result<Self> {
        let parse = |text: &str| int_value(ty, text, query.hex);
        let compare = Compare::compile(query, parse, |text| {
            if query.hex {
                parse_address(text).map(i128::from)
            } else {
                ty.integer_delta(text)
            }
        })?;
        Self::with_compare(ty, compare)
    }

    #[inline]
    fn matches(&self, bytes: &[u8], baseline: &[u8]) -> bool {
        let current = (self.decode)(bytes);
        let old = || (self.decode)(baseline);
        match self.compare {
            Compare::Exact(value) => current == value,
            Compare::Between(lo, hi) => (lo..=hi).contains(&current),
            Compare::Greater(value) => current > value,
            Compare::Less(value) => current < value,
            Compare::Changed => current != old(),
            Compare::Unchanged => current == old(),
            Compare::Increased => current > old(),
            Compare::Decreased => current < old(),
            Compare::IncreasedBy(delta) => delta != 0 && current - old() == delta,
            Compare::DecreasedBy(delta) => delta != 0 && old() - current == delta,
            Compare::Percent { mode, lo, hi } => {
                let old = old();
                let numerator = match mode {
                    Mode::Between => current * old.signum(),
                    Mode::IncreasedBy => current - old,
                    Mode::DecreasedBy => old - current,
                    _ => unreachable!(),
                };
                if old == 0 {
                    return mode == Mode::Between && current == 0;
                }
                if mode != Mode::Between && numerator <= 0 {
                    return false;
                }
                let scaled = numerator * PERCENT_DENOMINATOR;
                let denominator = old.abs();
                (lo * denominator..=hi * denominator).contains(&scaled)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Compare<T> {
    Exact(T),
    Between(T, T),
    Greater(T),
    Less(T),
    Changed,
    Unchanged,
    Increased,
    Decreased,
    IncreasedBy(T),
    DecreasedBy(T),
    Percent { mode: Mode, lo: i128, hi: i128 },
}

impl<T: Copy + PartialOrd> Compare<T> {
    fn compile(
        query: &Query,
        parse: impl Fn(&str) -> Result<T>,
        magnitude: impl Fn(&str) -> Result<T>,
    ) -> Result<Self> {
        Ok(match query.mode {
            mode if query.percentage => {
                let first = parse_percent(&query.value)?;
                let second = if query.value2.trim().is_empty() && mode != Mode::Between {
                    first
                } else {
                    parse_percent(&query.value2)?
                };
                let (lo, hi) = (first.min(second), first.max(second));
                if mode != Mode::Between && lo < 0 {
                    return Err(Error::Invalid("百分比变化量不能为负数".into()));
                }
                Self::Percent { mode, lo, hi }
            }
            Mode::Exact => Self::Exact(parse(&query.value)?),
            Mode::Between => {
                let first = parse(&query.value)?;
                let last = parse(&query.value2)?;
                if first <= last {
                    Self::Between(first, last)
                } else {
                    Self::Between(last, first)
                }
            }
            Mode::Greater => Self::Greater(parse(&query.value)?),
            Mode::Less => Self::Less(parse(&query.value)?),
            Mode::Changed => Self::Changed,
            Mode::Unchanged => Self::Unchanged,
            Mode::Increased => Self::Increased,
            Mode::Decreased => Self::Decreased,
            Mode::IncreasedBy => Self::IncreasedBy(magnitude(&query.value)?),
            Mode::DecreasedBy => Self::DecreasedBy(magnitude(&query.value)?),
            Mode::Unknown | Mode::Refresh => unreachable!(),
        })
    }
}

// The fixed scale compares percentages of full-width integers without sacrificing bits.
const PERCENT_SCALE: i128 = 1_000_000_000_000;
const PERCENT_DENOMINATOR: i128 = 100 * PERCENT_SCALE;

fn parse_percent(input: &str) -> Result<i128> {
    let invalid = || Error::Invalid("百分比最多支持 12 位小数且必须在有效范围内".into());
    let input = input
        .trim()
        .strip_suffix('%')
        .unwrap_or(input.trim())
        .trim();
    let (sign, digits) = match input.as_bytes().first() {
        Some(b'-') => (-1, &input[1..]),
        Some(b'+') => (1, &input[1..]),
        _ => (1, input),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if (whole.is_empty() && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|ch| ch.is_ascii_digit())
    {
        return Err(invalid());
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > 12 {
        return Err(invalid());
    }
    let parse_digits = |text: &str| {
        if text.is_empty() {
            Ok(0)
        } else {
            text.parse::<i128>().map_err(|_| invalid())
        }
    };
    let fraction = parse_digits(fraction)? * 10i128.pow((12 - fraction.len()) as u32);
    parse_digits(whole)?
        .checked_mul(PERCENT_SCALE)
        .and_then(|value| value.checked_add(fraction))
        .filter(|&value| value <= i128::MAX / i128::from(u64::MAX))
        .map(|value| sign * value)
        .ok_or_else(invalid)
}

pub(super) struct FloatMatch {
    width: usize,
    big_endian: bool,
    compare: Compare<f64>,
    mode: FloatMode,
    step: f64,
}

impl FloatMatch {
    fn compile(ty: ValueType, query: &Query) -> Result<Self> {
        let parse = |text: &str| float_value(ty, text, query.hex);
        let compare = Compare::compile(query, parse, |text| {
            let value = parse(text)?;
            if value < 0.0 {
                return Err(Error::Invalid("浮点变化量不能为负数".into()));
            }
            Ok(value)
        })?;
        Ok(Self {
            width: ty.width(),
            big_endian: ty.kind().is_big_endian(),
            compare,
            mode: query.float_mode,
            step: decimal_step(&query.value),
        })
    }

    fn decode(&self, bytes: &[u8]) -> f64 {
        match (self.width, self.big_endian) {
            (4, false) => f64::from(f32::from_le_bytes(bytes[..4].try_into().unwrap())),
            (4, true) => f64::from(f32::from_be_bytes(bytes[..4].try_into().unwrap())),
            (_, false) => f64::from_le_bytes(bytes[..8].try_into().unwrap()),
            (_, true) => f64::from_be_bytes(bytes[..8].try_into().unwrap()),
        }
    }

    fn cast(&self, value: f64) -> f64 {
        if self.width == 4 {
            f64::from(value as f32)
        } else {
            value
        }
    }

    fn matches(&self, bytes: &[u8], baseline: &[u8]) -> bool {
        let current = self.decode(bytes);
        let old = || self.decode(baseline);
        match self.compare {
            Compare::Exact(value) => self.compare_float(current, value),
            Compare::Between(lo, hi) => (lo..=hi).contains(&current),
            Compare::Greater(value) => current > value,
            Compare::Less(value) => current < value,
            Compare::Changed => current != old(),
            Compare::Unchanged => current == old(),
            Compare::Increased => current > old(),
            Compare::Decreased => current < old(),
            Compare::IncreasedBy(delta) => {
                let old = old();
                delta != 0.0 && current > old && self.compare_float(current, self.cast(old + delta))
            }
            Compare::DecreasedBy(delta) => {
                let old = old();
                delta != 0.0 && current < old && self.compare_float(current, self.cast(old - delta))
            }
            Compare::Percent { mode, lo, hi } => {
                let old = old();
                if !current.is_finite() || !old.is_finite() {
                    return false;
                }
                if old == 0.0 {
                    return mode == Mode::Between && current == 0.0;
                }
                let change = match mode {
                    Mode::Between => current / old,
                    Mode::IncreasedBy => (current - old) / old.abs(),
                    Mode::DecreasedBy => (old - current) / old.abs(),
                    _ => unreachable!(),
                };
                let denominator = PERCENT_DENOMINATOR as f64;
                (mode == Mode::Between || change > 0.0)
                    && (lo as f64 / denominator..=hi as f64 / denominator).contains(&change)
            }
        }
    }

    fn compare_float(&self, actual: f64, expected: f64) -> bool {
        if !actual.is_finite() || !expected.is_finite() {
            return false;
        }
        if actual == expected {
            return true;
        }
        match self.mode {
            FloatMode::Exact => false,
            FloatMode::Rounded => {
                let value = actual / self.step;
                let goal = expected / self.step;
                value.is_finite()
                    && goal.is_finite()
                    && value.round_ties_even() == goal.round_ties_even()
            }
            FloatMode::Extreme => {
                let lo = self.cast(expected - self.step);
                let hi = self.cast(expected + self.step);
                if self.width == 4 {
                    (lo..=hi).contains(&actual)
                } else {
                    actual > lo && actual < hi
                }
            }
            FloatMode::Truncated => (expected..self.cast(expected + self.step)).contains(&actual),
        }
    }
}

fn decimal_step(input: &str) -> f64 {
    let input = input.trim();
    let (mantissa, exponent) = input.split_once(['e', 'E']).unwrap_or((input, "0"));
    let digits = mantissa
        .split_once('.')
        .map_or(0, |(_, fraction)| fraction.len().min(308) as i32);
    let exponent = exponent.parse::<i32>().unwrap_or(0);
    10f64.powi(exponent.saturating_sub(digits).clamp(-308, 308))
}
