//! Bounded pointer-chain search over addresses serialized in snapshot data.

mod storage;
pub use storage::PointerSet;

use rayon::prelude::*;

use crate::scan::{Progress, worker_pool};
use crate::{Address, AddressBase, Error, Result, Snapshot};

pub const MAX_POINTER_DEPTH: usize = 16;
pub const MAX_POINTER_RESULTS: usize = 100_000;
// The reverse index is bounded independently of image size (32 MiB of entries
// with the 64-bit layout). Very dense images report an incomplete search.
const MAX_POINTER_INDEX: usize = 2 * 1024 * 1024;
const CHECK_INTERVAL: usize = 4096;
const MAX_SEARCH_NODES: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct PointerOptions {
    /// Width of the serialized pointer values, in bytes (4 or 8).
    pub pointer_width: usize,
    /// Maximum number of dereferences in each returned chain.
    pub max_depth: usize,
    /// Largest nonnegative offset that may be applied after each dereference.
    pub max_offset: u64,
    /// Alignment of absolute pointer locations. Zero selects `pointer_width`.
    pub alignment: u64,
    pub max_results: usize,
}

impl Default for PointerOptions {
    fn default() -> Self {
        Self {
            pointer_width: 8,
            max_depth: 3,
            max_offset: 4096,
            alignment: 0,
            max_results: 1000,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PointerResults {
    pub paths: Vec<Address>,
    /// More paths may exist outside the index or result budget.
    pub truncated: bool,
}

#[derive(Clone, Copy)]
struct PointerCell {
    value: u64,
    offset: u32,
}

/// Optional filters. Root restrictions apply only to the first location, never
/// to intermediate cells. Suffixes use the same dereference order as Address.
#[derive(Clone, Debug)]
pub struct PointerConstraints {
    pub min_depth: usize,
    pub negative_offsets: bool,
    pub skip_null: bool,
    pub root_start: Option<u64>,
    pub root_end: Option<u64>,
    pub ending_offsets: Vec<i64>,
}

impl Default for PointerConstraints {
    fn default() -> Self {
        Self {
            min_depth: 1,
            negative_offsets: false,
            skip_null: false,
            root_start: None,
            root_end: None,
            ending_offsets: Vec::new(),
        }
    }
}

impl PointerConstraints {
    fn validate(&self, opt: &PointerOptions) -> Result<()> {
        if !(1..=opt.max_depth).contains(&self.min_depth) || opt.max_depth > MAX_POINTER_DEPTH {
            return Err(Error::Invalid(format!(
                "指针链层数必须介于 1 和 {MAX_POINTER_DEPTH} 之间，最小值不得大于最大值"
            )));
        }
        if !(1..=MAX_POINTER_RESULTS).contains(&opt.max_results) {
            return Err(Error::Invalid(format!(
                "指针结果上限必须介于 1 和 {MAX_POINTER_RESULTS} 之间"
            )));
        }
        if opt.max_offset > i64::MAX as u64 {
            return Err(Error::Invalid("指针偏移超出有符号 64 位范围".into()));
        }
        if self.root_start.unwrap_or(0) > self.root_end.unwrap_or(u64::MAX) {
            return Err(Error::Invalid("根地址起点不能大于终点".into()));
        }
        if self.ending_offsets.len() > opt.max_depth
            || self.ending_offsets.iter().any(|offset| {
                offset.unsigned_abs() > opt.max_offset || *offset < 0 && !self.negative_offsets
            })
        {
            return Err(Error::Invalid(
                "结尾偏移不符合最大层数、偏移范围或负偏移选项".into(),
            ));
        }
        Ok(())
    }

    fn accepts(&self, address: u64, depth: usize) -> bool {
        depth >= self.min_depth.max(self.ending_offsets.len())
            && address >= self.root_start.unwrap_or(0)
            && address <= self.root_end.unwrap_or(u64::MAX)
    }

    fn incoming(&self, destination: u64, depth: usize, max_offset: u64) -> Option<(u64, u64)> {
        if let Some(&offset) = self.ending_offsets.iter().rev().nth(depth) {
            let value = destination.checked_add_signed(-offset)?;
            Some((value, value))
        } else {
            Some((
                destination.saturating_sub(max_offset),
                destination.saturating_add(if self.negative_offsets { max_offset } else { 0 }),
            ))
        }
    }
}

/// Search the original nonnegative range without any root or suffix filters.
pub fn scan_pointers(
    image: &Snapshot,
    target: u64,
    options: &PointerOptions,
    progress: &Progress,
) -> Result<PointerResults> {
    scan_pointers_with(
        image,
        target,
        options,
        &PointerConstraints::default(),
        progress,
    )
}

/// Return chains ordered by increasing length. The search uses an independent
/// traversal budget so a root filter does not discard required intermediate nodes.
pub fn scan_pointers_with(
    image: &Snapshot,
    target: u64,
    options: &PointerOptions,
    constraints: &PointerConstraints,
    progress: &Progress,
) -> Result<PointerResults> {
    progress.check()?;
    image.offset(target)?;
    validate_width(options.pointer_width)?;
    constraints.validate(options)?;
    let width = options.pointer_width;
    let alignment = if options.alignment == 0 {
        width as u64
    } else {
        options.alignment
    };
    let skipped = (alignment - image.base() % alignment) % alignment;
    let count = image
        .len()
        .checked_sub(width)
        .filter(|&last| skipped <= last as u64)
        .map_or(0, |last| ((last as u64 - skipped) / alignment + 1) as usize);
    progress.begin(count + options.max_results + 1)?;
    let Some((direct_min, direct_max)) = constraints.incoming(target, 0, options.max_offset) else {
        progress.finish()?;
        return Ok(PointerResults::default());
    };
    let mut cells = Vec::new();
    let mut direct = Vec::new();
    let minimum = image.base().saturating_sub(options.max_offset);
    let maximum = if constraints.negative_offsets {
        image.last().saturating_add(options.max_offset)
    } else {
        image.last()
    };
    let mut truncated = false;
    let mut reported = 0;
    for index in 0..count {
        if index.is_multiple_of(CHECK_INTERVAL) {
            progress.check()?;
            progress.advance(index - reported);
            reported = index;
        }
        let offset = (skipped + index as u64 * alignment) as usize;
        let value = read_pointer(&image.bytes()[offset..offset + width]);
        if (constraints.skip_null && value == 0) || !(minimum..=maximum).contains(&value) {
            continue;
        }
        let cell = PointerCell {
            value,
            offset: offset as u32,
        };
        let source = image.base() + offset as u64;
        // Direct edges are collected across the entire image even when the
        // reverse index cannot retain any more intermediate pointer cells.
        if (direct_min..=direct_max).contains(&value)
            && source != target
            && (options.max_depth > 1 || constraints.accepts(source, 1))
        {
            if direct.len() < MAX_SEARCH_NODES {
                direct.push(cell);
            } else {
                truncated = true;
            }
        }
        if options.max_depth > 1 {
            if cells.len() == MAX_POINTER_INDEX {
                truncated = true;
            } else {
                cells.push(cell);
            }
        }
    }
    progress.advance(count - reported);
    progress.check()?;
    if direct.is_empty() {
        progress.finish()?;
        return Ok(PointerResults::default());
    }
    let order = |cell: &PointerCell| (cell.value, cell.offset);
    let pool = (cells.len().max(direct.len()) >= 1 << 15)
        .then(worker_pool)
        .flatten();
    for entries in [&mut direct, &mut cells] {
        if let Some(pool) = pool {
            pool.install(|| entries.par_sort_unstable_by_key(order));
        } else {
            entries.sort_unstable_by_key(order);
        }
        progress.check()?;
    }
    let mut nodes = vec![Node::target(target)];
    let mut paths = Vec::new();
    let mut cursor = 0;
    let mut attempted = 0;
    'search: while cursor < nodes.len() {
        progress.check()?;
        let node = nodes[cursor];
        let depth = node.depth + 1;
        let incoming = if cursor == 0 {
            direct.as_slice()
        } else if let Some((min, max)) =
            constraints.incoming(node.address, node.depth, options.max_offset)
        {
            let lo = cells.partition_point(|cell| cell.value < min);
            let hi = cells.partition_point(|cell| cell.value <= max);
            &cells[lo..hi]
        } else {
            &[]
        };
        for cell in incoming {
            attempted += 1;
            // Bounding traversal also prevents quadratic work if many candidates
            // pass the reverse lookup but cannot satisfy the final root filter.
            if attempted > 16 * MAX_SEARCH_NODES {
                truncated = true;
                break 'search;
            }
            if attempted.is_multiple_of(CHECK_INTERVAL) {
                progress.check()?;
            }
            let source = image.base() + u64::from(cell.offset);
            if ancestor_contains(&nodes, cursor, source) {
                continue;
            }
            let child = Node {
                address: source,
                parent: cursor,
                offset: (i128::from(node.address) - i128::from(cell.value)) as i64,
                depth,
            };
            if constraints.accepts(source, depth) {
                if paths.len() == options.max_results {
                    truncated = true;
                    break 'search;
                }
                let mut offsets = Vec::with_capacity(depth);
                offsets.push(child.offset);
                let mut ancestor = cursor;
                while ancestor != 0 {
                    offsets.push(nodes[ancestor].offset);
                    ancestor = nodes[ancestor].parent;
                }
                paths.push(Address {
                    base: AddressBase::Absolute(source),
                    offsets,
                });
                progress.advance(1);
            }
            if depth < options.max_depth {
                if nodes.len() == MAX_SEARCH_NODES {
                    truncated = true;
                } else {
                    nodes.push(child);
                }
            }
        }
        cursor += 1;
    }
    progress.finish()?;
    Ok(PointerResults { paths, truncated })
}

#[derive(Clone, Copy)]
struct Node {
    address: u64,
    parent: usize,
    offset: i64,
    depth: usize,
}

impl Node {
    fn target(address: u64) -> Self {
        Self {
            address,
            parent: 0,
            offset: 0,
            depth: 0,
        }
    }
}

fn ancestor_contains(nodes: &[Node], mut index: usize, address: u64) -> bool {
    loop {
        let node = nodes[index];
        if node.address == address {
            return true;
        }
        if index == 0 {
            return false;
        }
        index = node.parent;
    }
}

/// Keep absolute chains that resolve to the new target without revisiting a cell.
/// Recheck can use a new snapshot with a different layout or target address.
pub fn recheck_pointers(
    image: &Snapshot,
    target: u64,
    paths: &[Address],
    pointer_width: usize,
    progress: &Progress,
) -> Result<Vec<Address>> {
    progress.check()?;
    image.offset(target)?;
    validate_width(pointer_width)?;
    if paths.len() > MAX_POINTER_RESULTS {
        return Err(Error::Invalid("待复查的指针链超出数量限制".into()));
    }
    progress.begin(paths.len())?;
    let mut matches = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if index % CHECK_INTERVAL == 0 {
            progress.check()?;
            if index != 0 {
                progress.advance(CHECK_INTERVAL);
            }
        }
        if resolves_without_cycle(image, path, pointer_width) == Some(target) {
            matches.push(path.clone());
        }
    }
    progress.finish()?;
    Ok(matches)
}

fn resolves_without_cycle(image: &Snapshot, path: &Address, pointer_width: usize) -> Option<u64> {
    let AddressBase::Absolute(mut address) = path.base else {
        return None;
    };
    if !(1..=MAX_POINTER_DEPTH).contains(&path.offsets.len()) {
        return None;
    }
    let mut visited = [0u64; MAX_POINTER_DEPTH];
    for (step, &offset) in path.offsets.iter().enumerate() {
        visited[step] = address;
        let bytes = image.read(address, pointer_width).ok()?;
        address = read_pointer(bytes).checked_add_signed(offset)?;
        if visited[..=step].contains(&address) {
            return None;
        }
    }
    Some(address)
}

fn validate_width(width: usize) -> Result<()> {
    if matches!(width, 4 | 8) {
        Ok(())
    } else {
        Err(Error::Invalid("指针宽度必须为 4 或 8 字节".into()))
    }
}

#[inline]
fn read_pointer(bytes: &[u8]) -> u64 {
    match bytes.len() {
        4 => u64::from(u32::from_le_bytes(bytes.try_into().unwrap())),
        8 => u64::from_le_bytes(bytes.try_into().unwrap()),
        _ => unreachable!("pointer width has been validated"),
    }
}
