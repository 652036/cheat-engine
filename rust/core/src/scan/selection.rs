//! Row selection, transactional offline edits and streaming export shared by
//! the command line and desktop. No operation changes the underlying search.
use std::{
    io::{BufWriter, Write},
    ops::Range,
    path::Path,
    sync::Arc,
};

use super::{Progress, Scan, Search, SearchHit};
use crate::{Error, Kind, Patch, Result, Snapshot, ValueType};

pub const MAX_BATCH_ROWS: usize = 4096;
pub const MAX_CSV_ROWS: usize = 1_000_000;
const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
const PREVIEW: usize = 128;

/// A sorted, coalesced set of zero-based display ranks. Selecting a billion
/// consecutive hits uses one interval, not a billion-element list.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct ResultRows {
    ranges: Vec<Range<usize>>,
    len: usize,
}

#[derive(PartialEq, Eq)]
pub(super) enum Coverage {
    Full,
    Partial,
    Empty,
}

impl ResultRows {
    pub fn all(count: usize) -> Self {
        Self::from(0..count)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.ranges.clear();
        self.len = 0;
    }

    pub fn contains(&self, row: usize) -> bool {
        let i = self.ranges.partition_point(|r| r.end <= row);
        self.ranges.get(i).is_some_and(|r| r.start <= row)
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.ranges.iter().cloned().flatten()
    }

    pub fn add(&mut self, mut range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let begin = self.ranges.partition_point(|r| r.end < range.start);
        let end = self.ranges.partition_point(|r| r.start <= range.end);
        if begin < end {
            range.start = range.start.min(self.ranges[begin].start);
            range.end = range.end.max(self.ranges[end - 1].end);
            self.len -= self.ranges[begin..end]
                .iter()
                .map(|r| r.len())
                .sum::<usize>();
        }
        self.len += range.len();
        self.ranges.splice(begin..end, [range]);
    }

    pub fn toggle(&mut self, row: usize) {
        let Some(end) = row.checked_add(1) else {
            return;
        };
        let i = self.ranges.partition_point(|r| r.end <= row);
        if let Some(r) = self.ranges.get(i).cloned().filter(|r| r.start <= row) {
            self.len -= 1;
            self.ranges.splice(
                i..i + 1,
                [r.start..row, end..r.end]
                    .into_iter()
                    .filter(|r| !r.is_empty()),
            );
        } else {
            self.add(row..end);
        }
    }

    pub(super) fn coverage(&self, range: Range<usize>) -> Coverage {
        let index = self.ranges.partition_point(|r| r.end <= range.start);
        match self.ranges.get(index) {
            Some(r) if r.start <= range.start && r.end >= range.end => Coverage::Full,
            Some(r) if r.start < range.end => Coverage::Partial,
            _ => Coverage::Empty,
        }
    }

    fn validate(&self, search: &Search) -> Result<()> {
        if self.ranges.last().is_some_and(|r| r.end > search.len()) {
            Err(Error::Invalid("选择的结果行已超出本次扫描范围".into()))
        } else {
            Ok(())
        }
    }
}

impl From<Range<usize>> for ResultRows {
    fn from(range: Range<usize>) -> Self {
        let mut rows = Self::default();
        rows.add(range);
        rows
    }
}

/// A literal is encoded separately for each row's type. A restore copies
/// the exact original bits, including NaNs, invalid text and embedded zeroes.
#[derive(Clone, Copy, Debug)]
pub enum RowEdit<'a> {
    Value(&'a str, bool),
    Restore(&'a Snapshot),
}

impl Search {
    /// Keep the selected rows, or remove them. The round number and both
    /// comparison snapshots are preserved. Refinement operates on the subset.
    pub fn filter_rows(&self, rows: &ResultRows, keep: bool, progress: &Progress) -> Result<Self> {
        rows.validate(self)?;
        progress.begin(self.len())?;
        let mut first_row = 0;
        let mut lanes = Vec::with_capacity(self.lanes().len());
        for lane in self.lanes() {
            let candidates =
                lane.candidates
                    .filter_rows(lane.grid.count, first_row, rows, keep, progress)?;
            first_row += lane.len();
            lanes.push(Scan {
                candidates: Arc::new(candidates),
                ..lane.clone()
            });
        }
        progress.finish()?;
        if let [lane] = lanes.as_slice() {
            Ok(Self::Single(lane.clone()))
        } else {
            Ok(Self::from_parallel(lanes))
        }
    }

    pub fn selected_hits(&self, rows: &ResultRows) -> Result<Vec<SearchHit>> {
        rows.validate(self)?;
        if rows.is_empty() || rows.len() > MAX_BATCH_ROWS {
            return Err(Error::Invalid(format!(
                "请选择 1 到 {MAX_BATCH_ROWS} 项结果"
            )));
        }
        rows.iter()
            .map(|index| {
                self.hit(index)
                    .ok_or_else(|| Error::Invalid("扫描结果行无效".into()))
            })
            .collect()
    }

    /// Expand selected groups into typed fields for a watch table. Fields
    /// marked "p" take precedence over implicitly selected fields.
    pub fn watch_hits(&self, rows: &ResultRows) -> Result<Vec<SearchHit>> {
        let selected = self.selected_hits(rows)?;
        let Some(pattern) = &self.lanes()[0].group else {
            return Ok(selected);
        };
        let mut expanded = Vec::new();
        for hit in selected {
            let data = self.image().read(hit.address, hit.ty.width())?;
            let fields = pattern
                .selected_fields(data)
                .ok_or_else(|| Error::Invalid("无序分组已改变，需再次精确扫描定位字段".into()))?;
            if fields.is_empty() {
                expanded.push(hit);
            }
            for (offset, ty) in fields {
                expanded.push(SearchHit {
                    address: hit.address + offset as u64,
                    ty,
                });
            }
            if expanded.len() > MAX_BATCH_ROWS {
                return Err(Error::Invalid(format!(
                    "展开后的字段数超过 {MAX_BATCH_ROWS} 项"
                )));
            }
        }
        Ok(expanded)
    }

    /// Prepare a single all-or-nothing transaction. Overlapping rows can be
    /// combined only when each requested bit agrees at every shared position.
    pub fn prepare_edits(
        &self,
        current: &Snapshot,
        rows: &ResultRows,
        edit: RowEdit<'_>,
    ) -> Result<Vec<Patch>> {
        if !current.same_layout(self.image())
            || matches!(edit,RowEdit::Restore(source) if !current.same_layout(source))
        {
            return Err(Error::Invalid("还原或编辑的快照布局不匹配".into()));
        }
        let mut hits = self.selected_hits(rows)?;
        hits.sort_by_key(|hit| hit.address);
        let mut plans: Vec<MaskedPatch> = Vec::new();
        let mut remaining = MAX_BATCH_BYTES;
        for hit in hits {
            let ty = hit.ty;
            remaining = remaining
                .checked_sub(ty.width())
                .ok_or_else(|| Error::Invalid("一次批量编辑的字段总宽度不能超过 8 MiB".into()))?;
            let old = current.read(hit.address, ty.width())?;
            let bytes = match edit {
                RowEdit::Value(value, hex) => ty.encode(value, old, hex)?,
                RowEdit::Restore(source) => source.read(hit.address, ty.width())?.to_vec(),
            };
            let mut plan = MaskedPatch::new(hit, bytes, old);
            if let Some(last) = plans.last_mut()
                && last.try_merge(&mut plan)?
            {
                continue;
            }
            plans.push(plan);
        }
        Ok(plans.into_iter().map(|p| p.patch).collect())
    }

    /// Write at most one million rows as UTF-8 CSV, preserving full addresses and
    /// marking truncated values. Numeric data never goes through spreadsheet formulas.
    pub fn export_csv(
        &self,
        path: &Path,
        overwrite: bool,
        current: &Snapshot,
        rows: &ResultRows,
        progress: &Progress,
    ) -> Result<()> {
        rows.validate(self)?;
        if !current.same_layout(self.image()) {
            return Err(Error::Invalid("当前快照与扫描结果布局不匹配".into()));
        }
        if rows.len() > MAX_CSV_ROWS {
            return Err(Error::Invalid(format!(
                "单次导出最多 {MAX_CSV_ROWS} 行，请先筛选或缩小选区"
            )));
        }
        progress.begin(rows.len())?;
        progress.save_file(path, overwrite, |file| {
            let mut output = BufWriter::new(file);
            writeln!(
                output,
                "address,type,units,bit_start,current,compared,first,truncated\r"
            )?;
            for (done, index) in rows.iter().enumerate() {
                if done.is_multiple_of(256) {
                    progress.check()?;
                }
                let hit = self
                    .hit(index)
                    .ok_or_else(|| Error::Invalid("扫描结果行无效".into()))?;
                let ty = hit.ty;
                write!(
                    output,
                    "0x{:X},{},{},{},",
                    hit.address,
                    ty.kind(),
                    ty.len(),
                    ty.bit_start()
                )?;
                for image in [current, self.previous_image(), self.first_image()] {
                    let data = image.read(hit.address, ty.width().min(PREVIEW))?;
                    let value = if ty.width() > PREVIEW {
                        ValueType::new(Kind::Bytes, PREVIEW)?.format(data, true)?
                    } else {
                        ty.format(data, false).or_else(|_| {
                            ValueType::new(Kind::Bytes, data.len())?.format(data, true)
                        })?
                    };
                    write_csv_value(&mut output, &value, ty.kind())?;
                }
                writeln!(output, "{}\r", u8::from(ty.width() > PREVIEW))?;
                progress.advance(1);
            }
            output.flush()?;
            progress.check()
        })
    }
}

fn write_csv_value(output: &mut impl Write, value: &str, kind: Kind) -> Result<()> {
    output.write_all(b"\"")?;
    if !kind.is_numeric()
        && value
            .trim_start_matches(|c: char| c.is_whitespace() || c.is_control() || c == '\u{feff}')
            .starts_with(['=', '+', '-', '@'])
    {
        output.write_all(b"'")?;
    }
    output.write_all(value.replace('"', "\"\"").as_bytes())?;
    output.write_all(b"\",")?;
    Ok(())
}

struct MaskedPatch {
    patch: Patch,
    masks: Vec<u8>,
}

impl MaskedPatch {
    fn new(hit: SearchHit, mut bytes: Vec<u8>, old: &[u8]) -> Self {
        let mut masks = vec![u8::MAX; bytes.len()];
        if hit.ty.kind() == Kind::Bits {
            masks[0] <<= hit.ty.bit_start();
            let last_bit = (hit.ty.bit_start() as usize + hit.ty.len() - 1) % 8;
            *masks.last_mut().unwrap() &= u8::MAX >> (7 - last_bit);
            for ((target, source), mask) in bytes.iter_mut().zip(old).zip(&masks) {
                *target = (*target & mask) | (*source & !mask);
            }
        }
        Self {
            patch: Patch {
                address: hit.address,
                bytes,
            },
            masks,
        }
    }

    fn try_merge(&mut self, other: &mut Self) -> Result<bool> {
        let delta = other.patch.address - self.patch.address;
        if delta > self.patch.bytes.len() as u64 {
            return Ok(false);
        }
        let delta = delta as usize;
        let overlap = (self.patch.bytes.len() - delta).min(other.patch.bytes.len());
        for index in 0..overlap {
            let existing = &mut self.patch.bytes[delta + index];
            let value = other.patch.bytes[index];
            let mask = other.masks[index];
            let used = &mut self.masks[delta + index];
            if (*existing ^ value) & *used & mask != 0 {
                return Err(Error::Invalid(format!(
                    "重叠的字段在 {:X} 请求了不同值，已取消整批修改",
                    other.patch.address + index as u64
                )));
            }
            *existing = (*existing & !mask) | (value & mask);
            *used |= mask;
        }
        self.patch
            .bytes
            .extend_from_slice(&other.patch.bytes[overlap..]);
        self.masks.extend_from_slice(&other.masks[overlap..]);
        Ok(true)
    }
}
