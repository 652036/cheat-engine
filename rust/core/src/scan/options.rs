//! Optional query modifiers kept separate from the original public Query type.

use super::{Mode, Query};
use crate::{Error, Kind, Result, ValueType};

/// Number and meaning of the independently filtered lanes of a search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchFamily {
    Single(Kind),
    Numeric,
    BitOffsets,
    TextEncodings,
}

/// Options are applied independently to each scan round. Inverted refinement
/// complements the matching predicate within the previous candidate set only.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchOptions {
    pub inverse: bool,
    /// Find the same bit string at all eight possible starting bits per byte.
    pub any_bit: bool,
    /// Parse an exact binary query as a decimal integer. `value_len` may fix
    /// the number of bits, including leading zeroes.
    pub decimal_bits: bool,
    /// Try both UTF-8 and UTF-16LE encodings of one string.
    pub both_strings: bool,
}

impl SearchOptions {
    pub(super) fn validate(&self, query: &Query) -> Result<()> {
        if self.inverse && matches!(query.mode, Mode::Unknown | Mode::Refresh) {
            return Err(Error::Invalid("未知值和刷新模式不能反向筛选".into()));
        }
        if (self.any_bit || self.decimal_bits) && (query.kind != Kind::Bits || query.all_numeric) {
            return Err(Error::Invalid(
                "遍历起始位和十进制位串只适用于位序列".into(),
            ));
        }
        if self.both_strings
            && (!matches!(query.kind, Kind::Utf8 | Kind::Utf16) || query.all_numeric)
        {
            return Err(Error::Invalid("同时匹配两种编码只适用于文本".into()));
        }
        Ok(())
    }

    pub(super) fn normalize(&self, query: &Query, previous: Option<ValueType>) -> Result<Query> {
        self.validate(query)?;
        let mut query = query.clone();
        if self.decimal_bits && query.mode == Mode::Exact {
            let raw = query
                .value
                .trim()
                .parse::<u64>()
                .map_err(|_| Error::Invalid("十进制位串需要非负的 64 位整数".into()))?;
            let significant = (u64::BITS - raw.leading_zeros()).max(1) as usize;
            let requested = previous.map_or(query.value_len, |ty| ty.len());
            let width = if requested == 0 {
                significant
            } else {
                requested
            };
            if !(significant..=64).contains(&width) {
                return Err(Error::Invalid(format!(
                    "此数值最少需要 {significant} 位，最多支持 64 位"
                )));
            }
            query.value = format!("{raw:0width$b}");
        }
        Ok(query)
    }
}
