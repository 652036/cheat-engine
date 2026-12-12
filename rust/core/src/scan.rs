//! Typed searches over immutable, caller-supplied snapshots.

mod candidates;
mod matcher;
mod mixed;
mod options;
mod selection;
mod storage;
pub use selection::{MAX_BATCH_ROWS, MAX_CSV_ROWS, ResultRows, RowEdit};
pub use storage::workspace::*;

use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rayon::prelude::*;

use crate::{Error, Kind, Result, Snapshot, ValueType, parse_address};
use candidates::{Candidates, Hits, Indices, TILE_SIZE};
use matcher::Matcher;
pub use mixed::{NumericScan, ParallelScan, Search, SearchHit};
pub use options::{SearchFamily, SearchOptions};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode {
    #[default]
    Exact,
    Between,
    Greater,
    Less,
    Unknown,
    Changed,
    Unchanged,
    Increased,
    Decreased,
    IncreasedBy,
    DecreasedBy,
    Refresh,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FloatMode {
    #[default]
    Exact,
    Rounded,
    Extreme,
    Truncated,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Any,
    Multiple(u64),
    Suffix(String),
}

/// Inclusive bounds for all bytes of each candidate, with absolute-address alignment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RangeSpec {
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub alignment: Alignment,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub kind: Kind,
    pub mode: Mode,
    pub value: String,
    pub value2: String,
    /// Interpret numeric input in hexadecimal. Exact single-type floats use raw bits.
    pub hex: bool,
    pub case_sensitive: bool,
    pub float_mode: FloatMode,
    /// Units of a variable-width value in an unknown first scan.
    pub value_len: usize,
    /// First bit of a bit pattern, counted from the least significant bit.
    pub bit_start: u8,
    /// During refinement, compare percentages of a baseline or percentage changes.
    pub percentage: bool,
    /// Select all six built-in unsigned integer and floating-point search lanes.
    pub all_numeric: bool,
}

impl Query {
    /// Validate a single-lane initial query and obtain its encoded width.
    pub fn initial_value_type(&self) -> Result<ValueType> {
        Scan::require_single(self, &SearchOptions::default())?;
        Matcher::compile(self, None).map(|(ty, _)| ty)
    }
}

impl Default for Query {
    fn default() -> Self {
        Self {
            kind: Kind::U32,
            mode: Mode::Exact,
            value: String::new(),
            value2: String::new(),
            hex: false,
            case_sensitive: true,
            float_mode: FloatMode::Exact,
            value_len: 0,
            bit_start: 0,
            percentage: false,
            all_numeric: false,
        }
    }
}

#[derive(Debug, Default)]
struct ProgressState {
    cancelled: AtomicBool,
    total: AtomicUsize,
    done: AtomicUsize,
    finished: AtomicBool,
}

/// A handle shared between the worker and its caller. Use a new handle per request.
#[derive(Clone, Debug, Default)]
pub struct Progress(Arc<ProgressState>);

impl Progress {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    pub fn fraction(&self) -> f32 {
        if self.0.finished.load(Ordering::Acquire) {
            return 1.0;
        }
        let total = self.0.total.load(Ordering::Acquire);
        let done = self.0.done.load(Ordering::Relaxed);
        if total == 0 {
            0.0
        } else {
            (done as f32 / total as f32).min(1.0 - f32::EPSILON)
        }
    }

    pub(crate) fn begin(&self, total: usize) -> Result<()> {
        self.check()?;
        self.0.finished.store(false, Ordering::Relaxed);
        self.0.done.store(0, Ordering::Relaxed);
        self.0.total.store(total, Ordering::Release);
        Ok(())
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn advance(&self, count: usize) {
        self.0.done.fetch_add(count, Ordering::Relaxed);
    }

    fn save_file(
        &self,
        path: &Path,
        overwrite: bool,
        write: impl FnOnce(&mut std::fs::File) -> Result<()>,
    ) -> Result<()> {
        crate::memory::save_with_check(path, overwrite, write, || self.check())?;
        // Once the atomic rename succeeds a late cancel cannot roll it back.
        self.0.finished.store(true, Ordering::Release);
        Ok(())
    }

    pub(crate) fn finish(&self) -> Result<()> {
        self.check()?;
        self.0.finished.store(true, Ordering::Release);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct Grid {
    first: usize,
    stride: u64,
    count: usize,
}

impl Grid {
    fn new(image: &Snapshot, width: usize, range: &RangeSpec) -> Result<Self> {
        if matches!((range.start, range.end), (Some(start), Some(end)) if start > end) {
            return Err(Error::Invalid("扫描起始地址大于结束地址".into()));
        }
        let (stride, remainder) = match &range.alignment {
            Alignment::Any => (1, 0),
            Alignment::Multiple(0) => {
                return Err(Error::Invalid("对齐参数必须大于零".into()));
            }
            Alignment::Multiple(stride) => (*stride, 0),
            Alignment::Suffix(text) => {
                let digits = text.trim();
                let digits = digits
                    .strip_prefix("0x")
                    .or_else(|| digits.strip_prefix("0X"))
                    .or_else(|| digits.strip_prefix('$'))
                    .unwrap_or(digits);
                if !(1..=16).contains(&digits.len())
                    || !digits.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(Error::Invalid("地址后缀需要 1 到 16 位十六进制数字".into()));
                }
                // A 16-digit suffix denotes exactly one absolute address.
                (
                    1u64.checked_shl((4 * digits.len()) as u32).unwrap_or(0),
                    parse_address(digits)?,
                )
            }
        };
        let empty = Self {
            first: 0,
            stride: 1,
            count: 0,
        };
        let start = image.base().max(range.start.unwrap_or(0));
        let end = image.last().min(range.end.unwrap_or(u64::MAX));
        let Some(last) = end.checked_sub((width - 1) as u64) else {
            return Ok(empty);
        };
        if start > last {
            return Ok(empty);
        }
        let first = if stride == 0 {
            if !(start..=last).contains(&remainder) {
                return Ok(empty);
            }
            remainder
        } else {
            let current = start % stride;
            let skip = if current <= remainder {
                remainder - current
            } else {
                stride - (current - remainder)
            };
            let Some(first) = start.checked_add(skip).filter(|&first| first <= last) else {
                return Ok(empty);
            };
            first
        };
        Ok(Self {
            first: (first - image.base()) as usize,
            stride,
            count: (last - first).checked_div(stride).unwrap_or(0) as usize + 1,
        })
    }

    #[inline]
    fn offset(self, index: usize) -> usize {
        self.first + (index as u64 * self.stride) as usize
    }
}

/// An immutable scan round. Cloning shares candidate storage and all snapshot bytes.
#[derive(Clone, Debug)]
pub struct Scan {
    group: Option<crate::Pattern>,
    grid: Grid,
    candidates: Arc<Candidates>,
    ty: ValueType,
    image: Snapshot,
    first: Snapshot,
    previous: Snapshot,
    round: usize,
}

impl Scan {
    pub fn first(
        image: &Snapshot,
        query: &Query,
        range: &RangeSpec,
        progress: &Progress,
    ) -> Result<Self> {
        Self::first_with_options(image, query, range, &SearchOptions::default(), progress)
    }

    pub fn first_with_options(
        image: &Snapshot,
        query: &Query,
        range: &RangeSpec,
        options: &SearchOptions,
        progress: &Progress,
    ) -> Result<Self> {
        progress.check()?;
        Self::require_single(query, options)?;
        let query = options.normalize(query, None)?;
        let (ty, matcher) = Matcher::compile(&query, None)?;
        let range = matcher.adjusted_range(range)?;
        let grid = Grid::new(image, ty.width(), &range)?;
        let matcher = matcher.inverted(options.inverse);
        progress.begin(grid.count)?;
        let scan = Self::initial(image, ty, grid, &matcher, progress)?;
        progress.finish()?;
        Ok(scan)
    }

    fn initial(
        image: &Snapshot,
        ty: ValueType,
        grid: Grid,
        matcher: &Matcher,
        progress: &Progress,
    ) -> Result<Self> {
        let candidates = Arc::new(Candidates::Grid(grid.count));
        let candidates = Self::filter(grid, &candidates, image, image, matcher, progress)?;
        Ok(Self {
            group: matcher.group().cloned(),
            grid,
            candidates,
            ty,
            image: image.clone(),
            first: image.clone(),
            previous: image.clone(),
            round: 1,
        })
    }

    pub fn next(
        &self,
        image: &Snapshot,
        query: &Query,
        reference: Option<&Snapshot>,
        progress: &Progress,
    ) -> Result<Self> {
        self.next_with_options(image, query, reference, &SearchOptions::default(), progress)
    }

    pub fn next_with_options(
        &self,
        image: &Snapshot,
        query: &Query,
        reference: Option<&Snapshot>,
        options: &SearchOptions,
        progress: &Progress,
    ) -> Result<Self> {
        progress.check()?;
        Self::require_single(query, options)?;
        let query = options.normalize(query, Some(self.ty))?;
        let reference = reference.unwrap_or(&self.image);
        self.validate_layout(image, reference)?;
        let (_, matcher) = Matcher::compile(&query, Some(self.ty))?;
        matcher.validate_previous_alignment(self.grid, image)?;
        let matcher = matcher.inverted(options.inverse);
        progress.begin(self.len())?;
        let scan = self.continued(image, reference, &matcher, progress)?;
        progress.finish()?;
        Ok(scan)
    }

    fn continued(
        &self,
        image: &Snapshot,
        reference: &Snapshot,
        matcher: &Matcher,
        progress: &Progress,
    ) -> Result<Self> {
        let round = self
            .round
            .checked_add(1)
            .ok_or_else(|| Error::Invalid("扫描轮次超出支持范围".into()))?;
        let candidates = Self::filter(
            self.grid,
            &self.candidates,
            image,
            reference,
            matcher,
            progress,
        )?;
        Ok(Self {
            group: matcher.group().cloned().or_else(|| self.group.clone()),
            grid: self.grid,
            candidates,
            ty: self.ty,
            image: image.clone(),
            first: self.first.clone(),
            previous: reference.clone(),
            round,
        })
    }

    pub fn len(&self) -> usize {
        self.candidates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Estimated candidate allocation size, excluding shared snapshot bytes.
    pub fn candidate_bytes(&self) -> usize {
        self.candidates.allocated_bytes()
    }

    pub fn address(&self, index: usize) -> Option<u64> {
        self.candidates
            .select(index)
            .map(|candidate| self.image.base() + self.grid.offset(candidate) as u64)
    }

    pub fn ty(&self) -> ValueType {
        self.ty
    }

    pub fn image(&self) -> &Snapshot {
        &self.image
    }

    pub fn first_image(&self) -> &Snapshot {
        &self.first
    }

    /// The snapshot used as the comparison baseline for this round.
    pub fn previous_image(&self) -> &Snapshot {
        &self.previous
    }

    pub fn round(&self) -> usize {
        self.round
    }

    /// Atomically export this round with its current, first and baseline snapshot
    /// bytes. Identical snapshots are shared and distinct bytes total up to 512 MiB.
    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        storage::save(self, path, overwrite)
    }

    /// Open a versioned `.cescan` round and validate its structure and checksum.
    pub fn load(path: &Path) -> Result<Self> {
        storage::load(path)
    }

    fn require_single(query: &Query, options: &SearchOptions) -> Result<()> {
        if query.all_numeric || options.any_bit || options.both_strings {
            Err(Error::Invalid("多类型扫描需要使用 Search".into()))
        } else {
            Ok(())
        }
    }

    fn validate_layout(&self, image: &Snapshot, reference: &Snapshot) -> Result<()> {
        if !self.image.same_layout(image) || !image.same_layout(reference) {
            return Err(Error::Invalid("对比快照的基址或大小不同".into()));
        }
        Ok(())
    }

    fn filter(
        grid: Grid,
        candidates: &Arc<Candidates>,
        image: &Snapshot,
        reference: &Snapshot,
        matcher: &Matcher,
        progress: &Progress,
    ) -> Result<Arc<Candidates>> {
        progress.check()?;
        if matcher.drops_all() {
            progress.advance(candidates.len());
            return Ok(Arc::new(Candidates::Grid(0)));
        }
        if matcher.keeps_all() || candidates.len() == 0 {
            progress.advance(candidates.len());
            return Ok(Arc::clone(candidates));
        }
        let equality = matcher.equality();
        if let Some((_, same)) = equality
            && std::ptr::eq(image.bytes(), reference.bytes())
        {
            progress.advance(candidates.len());
            return Ok(if same {
                Arc::clone(candidates)
            } else {
                Arc::new(Candidates::Grid(0))
            });
        }
        let byte_equality = equality
            .filter(|(ty, _)| grid.stride == 1 && ty.width() == 1 && ty.kind() != Kind::Bits);
        let contiguous_byte = if grid.stride == 1 {
            matcher.byte_needle()
        } else {
            None
        };
        let filter_tile = |tile| -> Result<(usize, Hits)> {
            let (start, indices) = candidates.tile(tile);
            let capacity = TILE_SIZE.min(grid.count - start);
            let matches = if let (Some((value, inverse)), Indices::Prefix(len)) =
                (contiguous_byte, &indices)
            {
                let offset = grid.offset(start);
                matcher::filter_byte_prefix(
                    &image.bytes()[offset..offset + len],
                    capacity,
                    value,
                    inverse,
                    progress,
                )?
            } else if let (Some((_, same)), Indices::Prefix(len)) = (byte_equality, &indices) {
                let offset = grid.offset(start);
                matcher::filter_equal_prefix(
                    &image.bytes()[offset..offset + len],
                    &reference.bytes()[offset..offset + len],
                    capacity,
                    same,
                    progress,
                )?
            } else {
                matcher.filter_tile(
                    indices,
                    capacity,
                    |index| grid.offset(start + index),
                    image.bytes(),
                    reference.bytes(),
                    progress,
                )?
            };
            Ok((start, matches))
        };
        let tiles = candidates.tile_count();
        let pool = (tiles >= 4 && candidates.len() >= TILE_SIZE)
            .then(worker_pool)
            .flatten();
        let filtered = if let Some(pool) = pool {
            pool.install(|| {
                (0..tiles)
                    .into_par_iter()
                    .map(filter_tile)
                    .collect::<Result<Vec<_>>>()
            })?
        } else {
            (0..tiles).map(filter_tile).collect::<Result<Vec<_>>>()?
        };
        Ok(Arc::new(Candidates::from_tiles(filtered, grid.count)))
    }
}

pub(crate) fn worker_pool() -> Option<&'static rayon::ThreadPool> {
    // Tiling keeps work cancellable and limits the number of simultaneously built blocks.
    // Use a shared pool so window/CLI jobs do not each spawn their own set of workers.
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(16));
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .thread_name(|index| format!("ce-scan-{index}"))
            .build()
            .ok()
    })
    .as_ref()
}
