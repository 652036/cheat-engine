//! Bounded pointer-chain search over addresses serialized in snapshot data.

use rayon::prelude::*;

use crate::scan::{Progress, worker_pool};
use crate::{Address, AddressBase, Error, Result, Snapshot};

pub const MAX_POINTER_DEPTH: usize = 16;
pub const MAX_POINTER_RESULTS: usize = 100_000;
// The reverse index is bounded independently of image size (32 MiB of entries
// with the 64-bit layout). Very dense images report an incomplete search.
const MAX_POINTER_INDEX: usize = 2 * 1024 * 1024;
const CHECK_INTERVAL: usize = 4096;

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

/// Return chains of lengths 1 through `max_depth`, ordered by increasing length.
/// Each intermediate dereference and the final destination lie in `image`.
pub fn scan_pointers(
    image: &Snapshot,
    target: u64,
    options: &PointerOptions,
    progress: &Progress,
) -> Result<PointerResults> {
    progress.check()?;
    image.offset(target)?;
    validate_width(options.pointer_width)?;
    if !(1..=MAX_POINTER_DEPTH).contains(&options.max_depth) {
        return Err(Error::Invalid(format!(
            "指针链深度必须介于 1 和 {MAX_POINTER_DEPTH} 之间"
        )));
    }
    if !(1..=MAX_POINTER_RESULTS).contains(&options.max_results) {
        return Err(Error::Invalid(format!(
            "指针结果上限必须介于 1 和 {MAX_POINTER_RESULTS} 之间"
        )));
    }
    if options.max_offset > i64::MAX as u64 {
        return Err(Error::Invalid("指针偏移超出有符号 64 位范围".into()));
    }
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
    let mut cells = Vec::new();
    let mut direct = Vec::new();
    let minimum = image.base().saturating_sub(options.max_offset);
    let direct_minimum = target.saturating_sub(options.max_offset);
    let mut truncated = false;
    let mut reported = 0;
    for index in 0..count {
        if index % CHECK_INTERVAL == 0 {
            progress.check()?;
            progress.advance(index - reported);
            reported = index;
        }
        let offset = (skipped + index as u64 * alignment) as usize;
        let value = read_pointer(&image.bytes()[offset..offset + width]);
        if !(minimum..=image.last()).contains(&value) {
            continue;
        }
        let cell = PointerCell {
            value,
            offset: offset as u32,
        };
        // Keep the first level complete even when the reverse index has reached
        // its budget. A distant direct hit can follow a long run of other values.
        if (direct_minimum..=target).contains(&value) && image.base() + offset as u64 != target {
            direct.push(cell);
            if direct.len() > options.max_results {
                truncated = true;
                break;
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
    direct.sort_unstable_by_key(order);
    if direct.len() <= options.max_results {
        let pool = (cells.len() >= 1 << 15).then(worker_pool).flatten();
        if let Some(pool) = pool {
            pool.install(|| cells.par_sort_unstable_by_key(order));
        } else {
            cells.sort_unstable_by_key(order);
        }
    }
    progress.check()?;
    let mut nodes = vec![Node::target(target)];
    let mut cursor = 0;
    'search: while cursor < nodes.len() {
        progress.check()?;
        let node = nodes[cursor];
        if node.depth < options.max_depth {
            let incoming = if cursor == 0 {
                direct.as_slice()
            } else {
                let minimum = node.address.saturating_sub(options.max_offset);
                let lo = cells.partition_point(|cell| cell.value < minimum);
                let hi = cells.partition_point(|cell| cell.value <= node.address);
                &cells[lo..hi]
            };
            for cell in incoming {
                let source = image.base() + u64::from(cell.offset);
                if ancestor_contains(&nodes, cursor, source) {
                    continue;
                }
                if nodes.len() > options.max_results {
                    truncated = true;
                    break 'search;
                }
                nodes.push(Node {
                    address: source,
                    parent: cursor,
                    offset: (node.address - cell.value) as i64,
                    depth: node.depth + 1,
                });
                if nodes.len() % CHECK_INTERVAL == 0 {
                    progress.check()?;
                }
            }
        }
        cursor += 1;
        progress.advance(1);
    }
    let mut paths = Vec::with_capacity(nodes.len() - 1);
    for index in 1..nodes.len() {
        if index % CHECK_INTERVAL == 0 {
            progress.check()?;
        }
        let root = nodes[index];
        let mut offsets = Vec::with_capacity(root.depth);
        let mut index = index;
        while index != 0 {
            offsets.push(nodes[index].offset);
            index = nodes[index].parent;
        }
        paths.push(Address {
            base: AddressBase::Absolute(root.address),
            offsets,
        });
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
