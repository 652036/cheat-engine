use super::{Compare, FloatMatch, IntegerMatch, Matcher, decimal_step};
use crate::{Error, Mode, Query, Result, ValueType, parse_address};

/// Compile a literal once, then project it to each native numeric lane.
#[derive(Clone, Copy)]
pub(in crate::scan) struct MixedOperands(Option<(Literal, Literal)>);

impl MixedOperands {
    pub(in crate::scan) fn parse(query: &Query) -> Result<Self> {
        if query.percentage
            || !matches!(
                query.mode,
                Mode::Exact
                    | Mode::Between
                    | Mode::Greater
                    | Mode::Less
                    | Mode::IncreasedBy
                    | Mode::DecreasedBy
            )
        {
            return Ok(Self(None));
        }
        let first = Literal::parse(&query.value, query.hex)?;
        let second = if query.mode == Mode::Between {
            Literal::parse(&query.value2, query.hex)?
        } else {
            first
        };
        if matches!(query.mode, Mode::IncreasedBy | Mode::DecreasedBy) && first.floor < 0 {
            return Err(Error::Invalid("数值变化量不能为负数".into()));
        }
        Ok(Self(Some((first, second))))
    }

    pub(in crate::scan) fn matcher(
        self,
        query: &Query,
        ty: ValueType,
        refining: bool,
    ) -> Result<Matcher> {
        let Some((first, second)) = self.0 else {
            let query = Query {
                kind: ty.kind(),
                ..query.clone()
            };
            return Matcher::compile(&query, refining.then_some(ty)).map(|(_, matcher)| matcher);
        };
        if !refining && matches!(query.mode, Mode::IncreasedBy | Mode::DecreasedBy) {
            return Err(Error::Invalid("此扫描模式需要已有的扫描结果".into()));
        }
        if ty.kind().is_float() {
            return Ok(if query.hex {
                Matcher::None
            } else {
                float_matcher(query, ty, first, second)
            });
        }
        integer_matcher(query, ty, first, second)
    }
}

fn integer_matcher(
    query: &Query,
    ty: ValueType,
    first: Literal,
    second: Literal,
) -> Result<Matcher> {
    let limit = (1i128 << (8 * ty.width())) - 1;
    let comparison = match query.mode {
        Mode::Exact => {
            if first.floor == first.ceil && (0..=limit).contains(&first.floor) {
                return Ok(Matcher::Bytes(
                    first.floor.to_le_bytes()[..ty.width()].into(),
                ));
            }
            return Ok(Matcher::None);
        }
        Mode::Between => {
            let lo = first.ceil.min(second.ceil).max(0);
            let hi = first.floor.max(second.floor).min(limit);
            if lo > hi {
                return Ok(Matcher::None);
            }
            if lo == 0 && hi == limit {
                return Ok(Matcher::All);
            }
            Compare::Between(lo, hi)
        }
        Mode::Greater => {
            if first.floor < 0 {
                return Ok(Matcher::All);
            }
            if first.floor >= limit {
                return Ok(Matcher::None);
            }
            Compare::Greater(first.floor)
        }
        Mode::Less => {
            if first.ceil > limit {
                return Ok(Matcher::All);
            }
            if first.ceil <= 0 {
                return Ok(Matcher::None);
            }
            Compare::Less(first.ceil)
        }
        Mode::IncreasedBy | Mode::DecreasedBy => {
            if first.floor != first.ceil || !(1..=limit).contains(&first.floor) {
                return Ok(Matcher::None);
            }
            if query.mode == Mode::IncreasedBy {
                Compare::IncreasedBy(first.floor)
            } else {
                Compare::DecreasedBy(first.floor)
            }
        }
        _ => unreachable!("the mode does not compare against a literal"),
    };
    Ok(Matcher::Integer(IntegerMatch::with_compare(
        ty, comparison,
    )?))
}

fn float_matcher(query: &Query, ty: ValueType, first: Literal, second: Literal) -> Matcher {
    let width = ty.width();
    let left = first.float(width);
    let right = second.float(width);
    let compare = match query.mode {
        Mode::Exact if width == 4 && !first.single.is_finite() => return Matcher::None,
        Mode::Exact => Compare::Exact(left),
        Mode::Between => Compare::Between(left.min(right), left.max(right)),
        Mode::Greater => Compare::Greater(left),
        Mode::Less => Compare::Less(left),
        Mode::IncreasedBy => Compare::IncreasedBy(left),
        Mode::DecreasedBy => Compare::DecreasedBy(left),
        _ => unreachable!("the mode does not compare against a literal"),
    };
    Matcher::Float(FloatMatch {
        width,
        big_endian: ty.kind().is_big_endian(),
        compare,
        mode: query.float_mode,
        step: decimal_step(&query.value),
    })
}

#[derive(Clone, Copy)]
struct Literal {
    floor: i128,
    ceil: i128,
    single: f32,
    double: f64,
}

impl Literal {
    fn parse(text: &str, hex: bool) -> Result<Self> {
        if hex {
            let integer = i128::from(parse_address(text)?);
            return Ok(Self {
                floor: integer,
                ceil: integer,
                single: 0.0,
                double: 0.0,
            });
        }
        let text = text.trim();
        let invalid = || Error::Invalid("全部数值类型扫描需要有限的十进制数值".into());
        let double = text.parse::<f64>().map_err(|_| invalid())?;
        let single = text.parse::<f32>().map_err(|_| invalid())?;
        if !double.is_finite() {
            return Err(invalid());
        }
        let (mantissa, exponent) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let negative = mantissa.starts_with('-');
        let mantissa = mantissa.trim_start_matches(['-', '+']);
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let exponent = exponent.parse::<i64>().unwrap_or_else(|_| {
            if exponent.starts_with('-') {
                i64::MIN
            } else {
                i64::MAX
            }
        });
        let decimal = (whole.len() as i64).saturating_add(exponent);
        let (mut integer, mut has_fraction) = (0i128, false);
        // Larger values are outside even the widest integer lane. Saturating here
        // leaves one precise sentinel above the largest usable unsigned threshold.
        const BIG: i128 = u64::MAX as i128 + 1;
        for (index, digit) in whole.bytes().chain(fraction.bytes()).enumerate() {
            let digit = i128::from(digit - b'0');
            if (index as i64) < decimal {
                integer = (integer * 10 + digit).min(BIG);
            } else if digit != 0 {
                has_fraction = true;
            }
        }
        let zeros = decimal.saturating_sub((whole.len() + fraction.len()) as i64);
        for _ in 0..zeros.clamp(0, 20) {
            integer = (integer * 10).min(BIG);
        }
        let rounded_up = integer + i128::from(has_fraction);
        let (floor, ceil) = if negative {
            (-rounded_up, -integer)
        } else {
            (integer, rounded_up)
        };
        Ok(Self {
            floor,
            ceil,
            single,
            double,
        })
    }

    fn float(self, width: usize) -> f64 {
        if width == 4 && self.single.is_finite() {
            f64::from(self.single)
        } else {
            self.double
        }
    }
}
