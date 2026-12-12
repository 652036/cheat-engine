//! Widths of optimized (#~) ECMA-335 metadata rows. Table and coded index
//! widths depend on row counts, independently of the three heap index widths.

use super::{Reader, invalid};
use crate::Result;

const COUNT: usize = 45;
pub(super) const TYPE_REF: usize = 1;
pub(super) const TYPE_DEF: usize = 2;
pub(super) const FIELD: usize = 4;
pub(super) const METHOD: usize = 6;
pub(super) const PARAM: usize = 8;
pub(super) const TYPE_SPEC: usize = 27;
pub(super) const NESTED: usize = 41;

pub(super) struct Tables<'a> {
    rows: [usize; COUNT],
    data: [&'a [u8]; COUNT],
    pub(super) string: usize,
    pub(super) blob: usize,
    guid: usize,
}

fn width(wide: bool) -> usize {
    if wide { 4 } else { 2 }
}

impl<'a> Tables<'a> {
    pub(super) fn read(bytes: &'a [u8]) -> Result<Self> {
        let mut input = Reader(bytes);
        input.take(4)?;
        let major = input.byte()?;
        let minor = input.byte()?;
        let heaps = input.byte()?;
        input.take(1)?;
        let mask = u64::from_le_bytes(input.array()?);
        input.take(8)?; // Sorted table mask, not used for lookup.
        if !matches!((major, minor), (2, 0) | (1, 0)) || heaps & !0x47 != 0 || mask >> COUNT != 0 {
            return Err(invalid("不支持的 .NET 元数据表版本或扩展"));
        }
        let mut tables = Self {
            rows: [0; COUNT],
            data: [&[]; COUNT],
            string: width(heaps & 1 != 0),
            guid: width(heaps & 2 != 0),
            blob: width(heaps & 4 != 0),
        };
        for (id, count) in tables.rows.iter_mut().enumerate() {
            if mask & (1 << id) != 0 {
                *count = input.le32()? as usize;
                if *count > 1_048_576 {
                    return Err(invalid(".NET 元数据表行数超出限制"));
                }
            }
        }
        if heaps & 0x40 != 0 {
            input.take(4)?;
        }
        if tables.count(0) != 1 || tables.count(TYPE_DEF) == 0 {
            return Err(invalid(".NET 元数据缺少模块或类型定义"));
        }
        if tables.count(TYPE_DEF) > super::MAX_MANAGED_TYPES
            || tables.count(TYPE_REF) > super::MAX_MANAGED_TYPES
            || tables.count(NESTED) > tables.count(TYPE_DEF)
            || tables.count(FIELD) + tables.count(METHOD) > super::MAX_MANAGED_MEMBERS
        {
            return Err(invalid(".NET 类型或成员数超出限制"));
        }
        for id in 0..COUNT {
            if tables.rows[id] == 0 {
                continue;
            }
            let bytes = tables
                .row_width(id)?
                .checked_mul(tables.rows[id])
                .ok_or_else(|| invalid(".NET 元数据表长度溢出"))?;
            tables.data[id] = input.take(bytes)?;
        }
        Ok(tables)
    }

    pub(super) fn table(&self, id: usize) -> Reader<'a> {
        Reader(self.data[id])
    }

    pub(super) fn count(&self, id: usize) -> usize {
        self.rows[id]
    }

    pub(super) fn index(&self, id: usize) -> usize {
        width(self.count(id) >= 1 << 16)
    }

    pub(super) fn coded(&self, bits: u32, ids: &[usize]) -> usize {
        width(ids.iter().any(|&t| self.count(t) >= (1 << (16 - bits))))
    }

    pub(super) fn type_ref_width(&self) -> usize {
        self.coded(2, &[TYPE_DEF, TYPE_REF, TYPE_SPEC])
    }

    pub(super) fn scope_width(&self) -> usize {
        self.coded(2, &[0, 26, 35, TYPE_REF])
    }

    fn row_width(&self, id: usize) -> Result<usize> {
        let s = self.string;
        let b = self.blob;
        let t = self.type_ref_width();
        let idx = |id| self.index(id);
        let code = |bits, ids: &[usize]| self.coded(bits, ids);
        Ok(match id {
            0 => 2 + s + 3 * self.guid,
            TYPE_REF => self.scope_width() + 2 * s,
            TYPE_DEF => 4 + 2 * s + t + idx(FIELD) + idx(METHOD),
            FIELD => 2 + s + b,
            METHOD => 8 + s + b + idx(PARAM),
            PARAM => 4 + s,
            9 => idx(TYPE_DEF) + t,
            10 => code(3, &[2, 1, 26, 6, 27]) + s + b,
            11 => 2 + code(2, &[4, 8, 23]) + b,
            12 => {
                code(
                    5,
                    &[
                        6, 4, 1, 2, 8, 9, 10, 0, 14, 23, 20, 17, 26, 27, 32, 35, 38, 39, 40, 42,
                        44, 43,
                    ],
                ) + code(3, &[6, 10])
                    + b
            }
            13 => code(1, &[4, 8]) + b,
            14 => 2 + code(2, &[2, 6, 32]) + b,
            15 => 6 + idx(2),
            16 => 4 + idx(4),
            17 => b,
            18 => idx(2) + idx(20),
            20 => 2 + s + t,
            21 => idx(2) + idx(23),
            23 => 2 + s + b,
            24 => 2 + idx(6) + code(1, &[20, 23]),
            25 => idx(2) + 2 * code(1, &[6, 10]),
            26 => s,
            TYPE_SPEC => b,
            28 => 2 + code(1, &[4, 6]) + s + idx(26),
            29 => 4 + idx(4),
            32 => 16 + b + 2 * s,
            33 => 4,
            34 => 12,
            35 => 12 + 2 * b + 2 * s,
            36 => 4 + idx(35),
            37 => 12 + idx(35),
            38 => 4 + s + b,
            39 => 8 + 2 * s + code(2, &[38, 35, 39]),
            40 => 8 + s + code(2, &[38, 35, 39]),
            NESTED => 2 * idx(TYPE_DEF),
            42 => 4 + code(1, &[2, 6]) + s,
            43 => code(1, &[6, 10]) + b,
            44 => idx(42) + t,
            _ => return Err(invalid("不支持的 .NET 指针表或增量编辑表")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coded_width_uses_tag_bits_and_exact_threshold() {
        let mut tables = Tables {
            rows: [0; COUNT],
            data: [&[]; COUNT],
            string: 2,
            guid: 2,
            blob: 4,
        };
        tables.rows[TYPE_REF] = 16_383;
        assert_eq!(tables.type_ref_width(), 2);
        tables.rows[TYPE_REF] += 1;
        assert_eq!(tables.type_ref_width(), 4);
        assert_eq!(tables.index(TYPE_REF), 2);
        tables.rows[PARAM] = 65_536;
        assert_eq!(tables.row_width(METHOD).unwrap(), 8 + 2 + 4 + 4);
        assert!(tables.row_width(3).is_err());
    }
}
