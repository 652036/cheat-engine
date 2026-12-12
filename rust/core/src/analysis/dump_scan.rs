//! Each block owns a disjoint range of candidate starts plus the bytes needed
//! to finish its last candidate. The single-snapshot scanner tests all values.

use super::{DumpFile, DumpRegion};
use crate::{
    Alignment, Error, MAX_SNAPSHOT_LEN, Mode, Progress, Query, RangeSpec, Result, Scan, Snapshot,
    ValueType,
};
use serde::Serialize;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const BLOCK_STARTS: u64 = 2 * 1024 * 1024;
pub const MAX_DUMP_SCAN_RESULTS: usize = 100_000;
const MAX_PREVIEW_BYTES: usize = 64;

#[derive(Clone, Debug)]
pub struct DumpScanOptions {
    /// Zero-based directory indices. An empty list denotes all captured regions.
    pub regions: Vec<usize>,
    pub start: Option<u64>,
    pub end: Option<u64>,
    /// Multiples of this number in the original virtual address space.
    pub alignment: u64,
    pub limit: usize,
}

impl Default for DumpScanOptions {
    fn default() -> Self {
        Self {
            regions: Vec::new(),
            start: None,
            end: None,
            alignment: 1,
            limit: 1000,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DumpScanProgress {
    current: Progress,
    completed: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
}

impl DumpScanProgress {
    pub fn cancel(&self) {
        self.current.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.current.is_cancelled()
    }
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Acquire);
        let completed = self.completed.load(Ordering::Acquire);
        if total == 0 {
            0.0
        } else {
            (completed as f64 / total as f64).min(1.0) as f32
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DumpHit {
    pub region: usize,
    pub address: u64,
    pub offset: u64,
    /// Typed value for short matches, otherwise the initial bytes in hexadecimal.
    pub value: String,
    pub value_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DumpScan {
    pub width: usize,
    pub regions_scanned: usize,
    pub count: u64,
    pub truncated: bool,
    pub hits: Vec<DumpHit>,
}

#[derive(Clone, Copy)]
struct Window {
    index: usize,
    region: DumpRegion,
    offset: u64,
    starts: u64,
}

impl DumpScanOptions {
    fn plan(&self, dump: &DumpFile, width: u64) -> Result<Vec<Window>> {
        if self.limit > MAX_DUMP_SCAN_RESULTS {
            return Err(Error::Invalid(format!(
                "最多保留 {MAX_DUMP_SCAN_RESULTS} 条转储命中"
            )));
        }
        if self.alignment == 0 {
            return Err(Error::Invalid("地址对齐必须大于零".into()));
        }
        let (low, high) = (self.start.unwrap_or(0), self.end.unwrap_or(u64::MAX));
        if low > high {
            return Err(Error::Invalid("起始地址大于结束地址".into()));
        }
        let indices = if self.regions.is_empty() {
            (0..dump.regions().len()).collect()
        } else {
            if self.regions.len() > 65_536 {
                return Err(Error::Invalid("选择的段编号过多".into()));
            }
            let mut indices = self.regions.clone();
            indices.sort_unstable();
            indices.dedup();
            indices
        };
        let mut windows = Vec::new();
        for index in indices {
            let region = dump.descriptor(index)?;
            let start = region.base.max(low);
            let end = (region.base + (region.len - 1)).min(high);
            let Some(last) = end.checked_sub(width - 1) else {
                continue;
            };
            if last < start {
                continue;
            }
            let adjust = (self.alignment - start % self.alignment) % self.alignment;
            if adjust > last - start {
                continue;
            }
            let first = start + adjust;
            let last = last - (last % self.alignment);
            windows.push(Window {
                index,
                region,
                offset: first - region.base,
                starts: last - first + 1,
            });
        }
        Ok(windows)
    }
}

impl DumpFile {
    /// Exact single-type search with inclusive absolute bounds. Count all hits
    /// and retain only the requested number of matches in directory order.
    pub fn scan(
        &self,
        query: &Query,
        options: &DumpScanOptions,
        progress: &DumpScanProgress,
    ) -> Result<DumpScan> {
        progress.current.check()?;
        if query.mode != Mode::Exact || query.all_numeric {
            return Err(Error::Invalid("转储查找只支持单一类型的精确匹配".into()));
        }
        let ty = query.initial_value_type()?;
        let width = ty.width() as u64;
        let plan = options.plan(self, width)?;
        let total = plan
            .iter()
            .try_fold(0u64, |sum, window| sum.checked_add(window.starts))
            .ok_or_else(|| Error::Invalid("待查找的段总长度超出范围".into()))?;
        progress.total.store(total.max(1), Ordering::Release);
        progress.completed.store(0, Ordering::Release);
        let mut result = DumpScan {
            width: ty.width(),
            regions_scanned: plan.len(),
            count: 0,
            truncated: false,
            hits: Vec::new(),
        };
        let range = RangeSpec {
            alignment: Alignment::Multiple(options.alignment),
            ..Default::default()
        };
        for window in plan {
            let mut consumed = 0;
            while consumed < window.starts {
                progress.current.check()?;
                let remaining = window.starts - consumed;
                let owned = BLOCK_STARTS.min(remaining);
                // Don't read the gap to the next aligned start when the stride
                // exceeds a block. The first start here is already aligned.
                let span = owned - 1 - (owned - 1) % options.alignment;
                let image = self.range(window.index, window.offset + consumed, span + width)?;
                let scan = Scan::first(&image, query, &range, &progress.current)?;
                result.append(&scan, window, options.limit, progress)?;
                let advance = span.saturating_add(options.alignment).min(remaining);
                consumed += advance;
                progress.completed.fetch_add(advance, Ordering::Release);
            }
        }
        progress.current.check()?;
        self.validate_stamp()?;
        progress.completed.store(total.max(1), Ordering::Release);
        result.truncated = result.count > result.hits.len() as u64;
        Ok(result)
    }

    /// Load a bounded window that includes the entire hit, preserving its
    /// original virtual address even for segments larger than a snapshot.
    pub fn hit_snapshot(&self, hit: &DumpHit, width: usize, window: usize) -> Result<Snapshot> {
        let region = self.descriptor(hit.region)?;
        if width == 0
            || !(width..=MAX_SNAPSHOT_LEN).contains(&window)
            || hit.offset >= region.len
            || region.base + hit.offset != hit.address
            || width as u64 > region.len - hit.offset
        {
            return Err(Error::Invalid("命中与转储段范围不一致".into()));
        }
        let length = region.len.min(window as u64);
        let left = (length - width as u64) / 2;
        let offset = hit.offset.saturating_sub(left).min(region.len - length);
        self.range(hit.region, offset, length)
    }
}

impl DumpScan {
    fn append(
        &mut self,
        scan: &Scan,
        window: Window,
        limit: usize,
        progress: &DumpScanProgress,
    ) -> Result<()> {
        self.count = self
            .count
            .checked_add(scan.len() as u64)
            .ok_or_else(|| Error::Invalid("命中数量超出范围".into()))?;
        let ty = scan.ty();
        for index in 0..scan.len().min(limit - self.hits.len()) {
            progress.current.check()?;
            let address = scan
                .address(index)
                .ok_or_else(|| Error::Invalid("命中索引失效".into()))?;
            let bytes = scan.image().read(address, ty.width())?;
            let (value, value_truncated) = preview(ty, bytes)?;
            self.hits.push(DumpHit {
                region: window.index,
                address,
                offset: address - window.region.base,
                value,
                value_truncated,
            });
        }
        Ok(())
    }
}

fn preview(ty: ValueType, bytes: &[u8]) -> Result<(String, bool)> {
    if bytes.len() <= MAX_PREVIEW_BYTES {
        return Ok((ty.format(bytes, false)?, false));
    }
    let raw = ValueType::new(crate::Kind::Bytes, MAX_PREVIEW_BYTES)?;
    Ok((raw.format(&bytes[..MAX_PREVIEW_BYTES], false)?, true))
}
