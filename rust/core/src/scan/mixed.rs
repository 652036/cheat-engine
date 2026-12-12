use std::path::Path;

use crate::{Error, Kind, Result, Snapshot, ValueType};

use super::matcher::{Matcher, MixedOperands};
use super::{Grid, Progress, Query, RangeSpec, Scan, SearchFamily, SearchOptions, storage};

pub(super) const NUMERIC_KINDS: [Kind; 6] = [
    Kind::U8,
    Kind::U16,
    Kind::U32,
    Kind::U64,
    Kind::F32,
    Kind::F64,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub address: u64,
    pub ty: ValueType,
}

/// A round of typed search. Multi-lane hits are grouped by type or starting bit.
/// Addresses within each lane are ascending and each hit keeps its own width.
#[derive(Clone, Debug)]
pub enum Search {
    Single(Scan),
    All(NumericScan),
    Patterns(ParallelScan),
}

impl Search {
    /// Build one numeric lane from validated absolute addresses. The caller
    /// verifies any external values against this exact immutable snapshot.
    /// Strict ascending order lets us index one tile at a time in O(hits).
    pub fn from_addresses(
        image: Snapshot,
        ty: ValueType,
        addresses: &[u64],
        progress: &Progress,
    ) -> Result<Self> {
        use super::candidates::{Candidates, HitBuilder, TILE_SIZE};

        progress.begin(addresses.len())?;
        if !ty.kind().is_numeric() {
            return Err(Error::Invalid("仅支持导入单一数值类型的地址列表".into()));
        }
        let grid = Grid::new(&image, ty.width(), &RangeSpec::default())?;
        if addresses.len() > grid.count {
            return Err(Error::Invalid("地址数量超出快照可容纳的范围".into()));
        }
        let mut tiles = Vec::new();
        let mut pos = 0;
        let mut prior = None;
        while pos < addresses.len() {
            progress.check()?;
            let first = image.offset(addresses[pos])?;
            let start = first / TILE_SIZE * TILE_SIZE;
            let count = TILE_SIZE.min(grid.count.saturating_sub(start));
            let mut hits = HitBuilder::new(count);
            let before = pos;
            while let Some(&address) = addresses.get(pos) {
                let offset = image.offset(address)?;
                if prior.is_some_and(|prev| prev >= offset) {
                    return Err(Error::Invalid("导入地址必须严格升序且不可重复".into()));
                }
                if offset >= grid.count {
                    return Err(Error::Invalid("导入的数值跨过快照末尾".into()));
                }
                if offset >= start + count {
                    break;
                }
                prior = Some(offset);
                hits.push(offset - start);
                pos += 1;
            }
            progress.advance(pos - before);
            tiles.push((start, hits.finish()));
        }
        let candidates = Candidates::from_tiles(tiles, grid.count);
        progress.finish()?;
        Ok(Self::Single(Scan {
            group: None,
            grid,
            candidates: std::sync::Arc::new(candidates),
            ty,
            first: image.clone(),
            previous: image.clone(),
            image,
            round: 1,
        }))
    }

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
        options.validate(query)?;
        if !query.all_numeric && !options.any_bit && !options.both_strings {
            return Scan::first_with_options(image, query, range, options, progress)
                .map(Self::Single);
        }
        let query = options.normalize(query, None)?;
        let mut plans = Vec::new();
        if query.all_numeric {
            let operands = MixedOperands::parse(&query)?;
            for kind in NUMERIC_KINDS {
                let ty = ValueType::new(kind, 0)?;
                let matcher = operands.matcher(&query, ty, false)?;
                plans.push((ty, matcher));
            }
        } else {
            for index in 0..if options.any_bit { 8 } else { 2 } {
                let lane = pattern_query(&query, options.any_bit, index);
                plans.push(Matcher::compile(&lane, None)?);
            }
        }
        let pending = plans
            .into_iter()
            .map(|(ty, matcher)| {
                let grid = Grid::new(image, ty.width(), range)?;
                Ok((ty, grid, invert_lane(matcher, &query, ty, options)))
            })
            .collect::<Result<Vec<_>>>()?;
        let slots = checked_count(pending.iter().map(|(_, grid, _)| grid.count))?;
        progress.begin(slots)?;
        let lanes = pending
            .into_iter()
            .map(|(ty, grid, matcher)| Scan::initial(image, ty, grid, &matcher, progress))
            .collect::<Result<Vec<_>>>()?;
        progress.finish()?;
        Ok(Self::from_parallel(lanes))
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
        if let Self::Single(scan) = self {
            return scan
                .next_with_options(image, query, reference, options, progress)
                .map(Self::Single);
        }
        let history = self.history();
        let reference = reference.unwrap_or(history.image());
        history.validate_layout(image, reference)?;
        let bits = self.family() == SearchFamily::BitOffsets;
        let strings = self.family() == SearchFamily::TextEncodings;
        if (options.any_bit && !bits) || (options.both_strings && !strings) {
            return Err(Error::Invalid(
                "再次扫描不能改变原有的位位置或字符串编码组合".into(),
            ));
        }
        let query = options.normalize(query, Some(history.ty()))?;
        let operands = if self.is_all() {
            Some(MixedOperands::parse(&query)?)
        } else {
            None
        };
        let matchers = self
            .lanes()
            .iter()
            .enumerate()
            .map(|(index, lane)| -> Result<_> {
                let matcher = if let Some(operands) = operands {
                    operands.matcher(&query, lane.ty(), true)?
                } else {
                    let lane_query = pattern_query(&query, bits, index as u8);
                    Matcher::compile(&lane_query, Some(lane.ty()))?.1
                };
                Ok(invert_lane(matcher, &query, lane.ty(), options))
            })
            .collect::<Result<Vec<_>>>()?;
        progress.begin(self.len())?;
        let lanes = self
            .lanes()
            .iter()
            .zip(matchers)
            .map(|(lane, matcher)| lane.continued(image, reference, &matcher, progress))
            .collect::<Result<Vec<_>>>()?;
        progress.finish()?;
        Ok(Self::from_parallel(lanes))
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Single(scan) => scan.len(),
            Self::All(scan) | Self::Patterns(scan) => scan.len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Estimated candidate allocation size, excluding shared snapshot bytes.
    pub fn candidate_bytes(&self) -> usize {
        self.lanes().iter().map(Scan::candidate_bytes).sum()
    }

    pub fn hit(&self, mut index: usize) -> Option<SearchHit> {
        let lane = self.lanes().iter().find(|lane| {
            if index < lane.len() {
                true
            } else {
                index -= lane.len();
                false
            }
        })?;
        lane.address(index).map(|address| SearchHit {
            address,
            ty: lane.ty(),
        })
    }

    pub fn address(&self, index: usize) -> Option<u64> {
        self.hit(index).map(|hit| hit.address)
    }

    pub fn single_type(&self) -> Option<ValueType> {
        match self {
            Self::Single(scan) => Some(scan.ty()),
            _ => None,
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All(_))
    }

    pub fn family(&self) -> SearchFamily {
        match self {
            Self::Single(scan) => SearchFamily::Single(scan.ty().kind()),
            Self::All(_) => SearchFamily::Numeric,
            Self::Patterns(scan) if scan.lanes[0].ty().kind() == Kind::Bits => {
                SearchFamily::BitOffsets
            }
            Self::Patterns(_) => SearchFamily::TextEncodings,
        }
    }

    pub fn image(&self) -> &Snapshot {
        self.history().image()
    }
    pub fn first_image(&self) -> &Snapshot {
        self.history().first_image()
    }
    pub fn previous_image(&self) -> &Snapshot {
        self.history().previous_image()
    }
    pub fn round(&self) -> usize {
        self.history().round()
    }

    /// Describes all value types, including any lane with zero remaining results.
    pub fn types(&self) -> impl Iterator<Item = ValueType> + '_ {
        self.lanes().iter().map(Scan::ty)
    }

    fn history(&self) -> &Scan {
        &self.lanes()[0]
    }

    pub(super) fn lanes(&self) -> &[Scan] {
        match self {
            Self::Single(scan) => std::slice::from_ref(scan),
            Self::All(scan) | Self::Patterns(scan) => &scan.lanes,
        }
    }

    pub(super) fn from_parallel(lanes: Vec<Scan>) -> Self {
        let numeric = lanes[0].ty().kind().is_numeric();
        let scan = ParallelScan {
            len: lanes.iter().map(Scan::len).sum(),
            lanes: lanes.into_boxed_slice(),
        };
        if numeric {
            Self::All(scan)
        } else {
            Self::Patterns(scan)
        }
    }

    /// Atomically export this round with up to 512 MiB of distinct snapshot bytes.
    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        storage::save_search(self, path, overwrite)
    }

    /// Load an exported single or multi-lane search with its snapshots.
    pub fn load(path: &Path) -> Result<Self> {
        storage::load_search(path)
    }
}

impl From<Scan> for Search {
    fn from(scan: Scan) -> Self {
        Self::Single(scan)
    }
}

/// Independent candidate sets over the same snapshots.
#[derive(Clone, Debug)]
pub struct ParallelScan {
    lanes: Box<[Scan]>,
    len: usize,
}

pub type NumericScan = ParallelScan;

fn pattern_query(query: &Query, bits: bool, index: u8) -> Query {
    let mut lane = query.clone();
    if bits {
        lane.kind = Kind::Bits;
        lane.bit_start = index;
    } else {
        lane.kind = if index == 0 { Kind::Utf8 } else { Kind::Utf16 };
    }
    lane
}

fn invert_lane(matcher: Matcher, query: &Query, ty: ValueType, options: &SearchOptions) -> Matcher {
    // Hexadecimal literals in mixed searches omit float lanes even when inverted.
    let omitted = query.hex
        && ty.kind().is_float()
        && !query.percentage
        && matches!(
            query.mode,
            super::Mode::Exact
                | super::Mode::Greater
                | super::Mode::Less
                | super::Mode::Between
                | super::Mode::IncreasedBy
                | super::Mode::DecreasedBy
        );
    matcher.inverted(options.inverse && !omitted)
}

pub(super) fn checked_count(mut sizes: impl Iterator<Item = usize>) -> Result<usize> {
    sizes
        .try_fold(0usize, |total, count| total.checked_add(count))
        .ok_or_else(|| Error::Invalid("扫描候选数超出当前平台的可用范围".into()))
}
