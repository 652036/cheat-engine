use std::path::Path;

use crate::{Kind, Result, Snapshot, ValueType};

use super::matcher::MixedOperands;
use super::{Grid, Progress, Query, RangeSpec, Scan, storage};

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

/// A round of typed or mixed numeric search. Mixed hits are grouped by type in
/// this order: U8, U16, U32, U64, F32, F64. Addresses are increasing within each type.
#[derive(Clone, Debug)]
pub enum Search {
    Single(Scan),
    All(NumericScan),
}

impl Search {
    pub fn first(
        image: &Snapshot,
        query: &Query,
        range: &RangeSpec,
        progress: &Progress,
    ) -> Result<Self> {
        if query.all_numeric {
            NumericScan::first(image, query, range, progress).map(Self::All)
        } else {
            Scan::first(image, query, range, progress).map(Self::Single)
        }
    }

    pub fn next(
        &self,
        image: &Snapshot,
        query: &Query,
        reference: Option<&Snapshot>,
        progress: &Progress,
    ) -> Result<Self> {
        match self {
            Self::Single(scan) => scan
                .next(image, query, reference, progress)
                .map(Self::Single),
            Self::All(scan) => scan.next(image, query, reference, progress).map(Self::All),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Single(scan) => scan.len(),
            Self::All(scan) => scan.len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Estimated candidate allocation size, excluding shared snapshot bytes.
    pub fn candidate_bytes(&self) -> usize {
        match self {
            Self::Single(scan) => scan.candidate_bytes(),
            Self::All(scan) => scan.lanes.iter().map(Scan::candidate_bytes).sum(),
        }
    }

    pub fn hit(&self, mut index: usize) -> Option<SearchHit> {
        let lane = match self {
            Self::Single(scan) => scan,
            Self::All(scan) => scan.lanes.iter().find(|lane| {
                if index < lane.len() {
                    true
                } else {
                    index -= lane.len();
                    false
                }
            })?,
        };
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
            Self::All(_) => None,
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All(_))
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

    fn history(&self) -> &Scan {
        match self {
            Self::Single(scan) => scan,
            Self::All(scan) => &scan.lanes[0],
        }
    }

    /// Atomically export this round with up to 512 MiB of distinct snapshot bytes.
    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        match self {
            Self::Single(scan) => scan.save(path, overwrite),
            Self::All(scan) => storage::save_mixed(scan, path, overwrite),
        }
    }

    /// Load an exported single-type or mixed numeric search with its snapshots.
    pub fn load(path: &Path) -> Result<Self> {
        storage::load_search(path)
    }
}

impl From<Scan> for Search {
    fn from(scan: Scan) -> Self {
        Self::Single(scan)
    }
}

/// The six independent candidate lanes of a mixed numeric round.
#[derive(Clone, Debug)]
pub struct NumericScan {
    pub(super) lanes: Box<[Scan]>,
    len: usize,
}

impl NumericScan {
    pub(super) fn from_lanes(lanes: Vec<Scan>) -> Self {
        debug_assert_eq!(lanes.len(), NUMERIC_KINDS.len());
        Self {
            len: lanes.iter().map(Scan::len).sum(),
            lanes: lanes.into_boxed_slice(),
        }
    }

    fn first(
        image: &Snapshot,
        query: &Query,
        range: &RangeSpec,
        progress: &Progress,
    ) -> Result<Self> {
        progress.check()?;
        let operands = MixedOperands::parse(query)?;
        let pending = NUMERIC_KINDS.map(|kind| -> Result<_> {
            let ty = ValueType::new(kind, 0)?;
            let matcher = operands.matcher(query, ty, false)?;
            let grid = Grid::new(image, ty.width(), range)?;
            Ok((ty, grid, matcher))
        });
        let pending = pending.into_iter().collect::<Result<Vec<_>>>()?;
        progress.begin(pending.iter().map(|(_, grid, _)| grid.count).sum())?;
        let lanes = pending
            .into_iter()
            .map(|(ty, grid, matcher)| Scan::initial(image, ty, grid, &matcher, progress))
            .collect::<Result<Vec<_>>>()?;
        progress.finish()?;
        Ok(Self::from_lanes(lanes))
    }

    fn next(
        &self,
        image: &Snapshot,
        query: &Query,
        reference: Option<&Snapshot>,
        progress: &Progress,
    ) -> Result<Self> {
        progress.check()?;
        let history = &self.lanes[0];
        let reference = reference.unwrap_or(history.image());
        history.validate_layout(image, reference)?;
        let operands = MixedOperands::parse(query)?;
        let matchers = self
            .lanes
            .iter()
            .map(|lane| operands.matcher(query, lane.ty(), true))
            .collect::<Result<Vec<_>>>()?;
        progress.begin(self.len)?;
        let lanes = self
            .lanes
            .iter()
            .zip(matchers)
            .map(|(lane, matcher)| lane.continued(image, reference, &matcher, progress))
            .collect::<Result<Vec<_>>>()?;
        progress.finish()?;
        Ok(Self::from_lanes(lanes))
    }
}
