use super::Progress;
use super::selection::{Coverage, ResultRows};
use std::io::{Read, Write};
use std::sync::Arc;

use crate::{Error, Result};

// Each tile uses at most 64 Ki candidate slots and local u16 indices. For dense
// matches, a bit per slot plus small rank checkpoints cost less than a list.
pub(super) const TILE_SIZE: usize = 1 << 16;
const WORD_BITS: usize = u64::BITS as usize;
const CHECKPOINT_WORDS: usize = 8;
const TILE_HEADER_BYTES: usize = 9;
const TILE_MAX_DATA_BYTES: usize = TILE_SIZE / 8;

pub(super) const TILE_MAX_RECORD_BYTES: usize = TILE_HEADER_BYTES + TILE_MAX_DATA_BYTES;

#[derive(Debug)]
pub(super) enum Candidates {
    Grid(usize),
    Tiled { len: usize, tiles: Vec<Tile> },
}

#[derive(Debug)]
pub(super) struct Tile {
    start: usize,
    end_rank: usize,
    hits: Hits,
}

impl Candidates {
    pub(super) fn from_tiles(filtered: Vec<(usize, Hits)>, grid_count: usize) -> Self {
        let mut len = 0;
        let tiles = filtered
            .into_iter()
            .filter(|(_, hits)| hits.len() != 0)
            .map(|(start, hits)| {
                len += hits.len();
                Tile {
                    start,
                    end_rank: len,
                    hits,
                }
            })
            .collect();
        if len == grid_count || len == 0 {
            Self::Grid(len)
        } else {
            Self::Tiled { len, tiles }
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Grid(len) | Self::Tiled { len, .. } => *len,
        }
    }

    pub(super) fn allocated_bytes(&self) -> usize {
        let overhead = size_of::<Self>() + 2 * size_of::<usize>();
        match self {
            Self::Grid(_) => overhead,
            Self::Tiled { tiles, .. } => {
                overhead
                    + tiles.capacity() * size_of::<Tile>()
                    + tiles
                        .iter()
                        .map(|tile| tile.hits.allocated_bytes())
                        .sum::<usize>()
            }
        }
    }

    pub(super) fn tile_count(&self) -> usize {
        match self {
            Self::Grid(len) => len.div_ceil(TILE_SIZE),
            Self::Tiled { tiles, .. } => tiles.len(),
        }
    }

    pub(super) fn tile(&self, index: usize) -> (usize, Indices<'_>) {
        match self {
            Self::Grid(len) => {
                let start = index * TILE_SIZE;
                (start, Indices::Prefix(TILE_SIZE.min(len - start)))
            }
            Self::Tiled { tiles, .. } => {
                let tile = &tiles[index];
                (tile.start, tile.hits.indices())
            }
        }
    }

    pub(super) fn select(&self, rank: usize) -> Option<usize> {
        if rank >= self.len() {
            return None;
        }
        match self {
            Self::Grid(_) => Some(rank),
            Self::Tiled { tiles, .. } => {
                let tile = &tiles[tiles.partition_point(|tile| tile.end_rank <= rank)];
                let local_rank = rank - (tile.end_rank - tile.hits.len());
                Some(tile.start + tile.hits.select(local_rank))
            }
        }
    }

    // Selection is expressed in visible row numbers, not grid indices. Reuse
    // whole unchanged tiles, including their shared rank indexes and bitmaps.
    pub(super) fn filter_rows(
        &self,
        grid_count: usize,
        mut row: usize,
        rows: &ResultRows,
        keep: bool,
        progress: &Progress,
    ) -> Result<Self> {
        let mut filtered = Vec::with_capacity(self.tile_count());
        for index in 0..self.tile_count() {
            progress.check()?;
            let (start, hits) = match self {
                Self::Grid(len) => {
                    let start = index * TILE_SIZE;
                    (start, Hits::Prefix(TILE_SIZE.min(len - start)))
                }
                Self::Tiled { tiles, .. } => (tiles[index].start, tiles[index].hits.clone()),
            };
            let count = hits.len();
            let end = row + count;
            match rows.coverage(row..end) {
                Coverage::Full if keep => filtered.push((start, hits)),
                Coverage::Empty if !keep => filtered.push((start, hits)),
                Coverage::Partial => {
                    let mut at = row;
                    let mut builder = HitBuilder::new(TILE_SIZE.min(grid_count - start));
                    hits.indices().try_each(|index| {
                        if rows.contains(at) == keep {
                            builder.push(index);
                        }
                        at += 1;
                        Ok(())
                    })?;
                    filtered.push((start, builder.finish()));
                }
                _ => {}
            }
            row = end;
            progress.advance(count);
        }
        Ok(Self::from_tiles(filtered, grid_count))
    }

    pub(super) fn storage_len(&self) -> (usize, usize) {
        match self {
            Self::Grid(_) => (0, 0),
            Self::Tiled { tiles, .. } => {
                let bytes = tiles
                    .iter()
                    .map(|tile| TILE_HEADER_BYTES + tile.hits.storage_len())
                    .sum();
                (tiles.len(), bytes)
            }
        }
    }

    pub(super) fn write_storage(&self, output: &mut impl Write) -> Result<()> {
        let Self::Tiled { tiles, .. } = self else {
            return Ok(());
        };
        let mut bytes = [0; TILE_MAX_DATA_BYTES];
        for tile in tiles {
            output.write_all(&((tile.start / TILE_SIZE) as u32).to_le_bytes())?;
            output.write_all(&[tile.hits.storage_code()])?;
            output.write_all(&(tile.hits.len() as u32).to_le_bytes())?;
            match &tile.hits {
                Hits::Prefix(_) => continue,
                Hits::Sparse(indices) => {
                    for (chunk, index) in
                        bytes.as_chunks_mut::<2>().0.iter_mut().zip(indices.iter())
                    {
                        *chunk = index.to_le_bytes();
                    }
                }
                Hits::Bitmap(bitmap) => {
                    for (chunk, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(&bitmap.words)
                    {
                        *chunk = word.to_le_bytes();
                    }
                }
            }
            output.write_all(&bytes[..tile.hits.storage_len()])?;
        }
        Ok(())
    }

    pub(super) fn read_storage(
        input: &mut impl Read,
        grid_count: usize,
        hit_count: usize,
        tile_count: usize,
    ) -> Result<Self> {
        if tile_count == 0 {
            return if hit_count == 0 || hit_count == grid_count {
                Ok(Self::Grid(hit_count))
            } else {
                Err(invalid_candidates())
            };
        }
        let grid_tiles = grid_count.div_ceil(TILE_SIZE);
        if tile_count > grid_tiles || hit_count < tile_count || hit_count >= grid_count {
            return Err(invalid_candidates());
        }
        let mut records = Vec::with_capacity(tile_count);
        let mut bytes = [0; TILE_MAX_DATA_BYTES];
        let mut previous = None;
        let mut len = 0;
        for _ in 0..tile_count {
            let mut header = [0u8; TILE_HEADER_BYTES];
            input.read_exact(&mut header)?;
            let tile = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
            let count = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
            if tile >= grid_tiles || previous.is_some_and(|previous| tile <= previous) {
                return Err(invalid_candidates());
            }
            previous = Some(tile);
            let start = tile * TILE_SIZE;
            let capacity = TILE_SIZE.min(grid_count - start);
            if count == 0 || count > capacity || count > hit_count - len {
                return Err(invalid_candidates());
            }
            len += count;
            let bit_words = capacity.div_ceil(WORD_BITS);
            let hits = match header[4] {
                0 => Hits::Prefix(count),
                1 if count <= bit_words * 4 => {
                    input.read_exact(&mut bytes[..count * 2])?;
                    let indices = bytes[..count * 2]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes)
                        .collect::<Arc<[_]>>();
                    if usize::from(indices[count - 1]) >= capacity
                        || !indices.windows(2).all(|pair| pair[0] < pair[1])
                    {
                        return Err(invalid_candidates());
                    }
                    Hits::Sparse(indices)
                }
                2 => {
                    input.read_exact(&mut bytes[..bit_words * 8])?;
                    let words = bytes[..bit_words * 8]
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .copied()
                        .map(u64::from_le_bytes)
                        .collect::<Vec<_>>();
                    let tail = capacity % WORD_BITS;
                    if (tail != 0 && words[bit_words - 1] >> tail != 0)
                        || words
                            .iter()
                            .map(|word| word.count_ones() as usize)
                            .sum::<usize>()
                            != count
                    {
                        return Err(invalid_candidates());
                    }
                    Hits::Bitmap(Arc::new(Bitmap::new(count, words)))
                }
                _ => return Err(invalid_candidates()),
            };
            records.push(Tile {
                start,
                end_rank: len,
                hits,
            });
        }
        if len != hit_count {
            return Err(invalid_candidates());
        }
        Ok(Self::Tiled {
            len,
            tiles: records,
        })
    }
}

fn invalid_candidates() -> Error {
    Error::Invalid("扫描文件中的结果位置或数量无效".into())
}

#[derive(Clone, Debug)]
pub(super) enum Hits {
    Prefix(usize),
    Sparse(Arc<[u16]>),
    Bitmap(Arc<Bitmap>),
}

impl Hits {
    fn allocated_bytes(&self) -> usize {
        self.storage_len()
            + match self {
                Self::Bitmap(bitmap) => bitmap.end_ranks.len() * size_of::<u32>(),
                _ => 0,
            }
    }

    fn storage_len(&self) -> usize {
        match self {
            Self::Prefix(_) => 0,
            Self::Sparse(indices) => indices.len() * size_of::<u16>(),
            Self::Bitmap(bitmap) => bitmap.words.len() * size_of::<u64>(),
        }
    }

    fn storage_code(&self) -> u8 {
        match self {
            Self::Prefix(_) => 0,
            Self::Sparse(_) => 1,
            Self::Bitmap(_) => 2,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Prefix(len) => *len,
            Self::Sparse(indices) => indices.len(),
            Self::Bitmap(bitmap) => bitmap.len,
        }
    }

    fn select(&self, rank: usize) -> usize {
        match self {
            Self::Prefix(_) => rank,
            Self::Sparse(indices) => usize::from(indices[rank]),
            Self::Bitmap(bitmap) => bitmap.select(rank),
        }
    }

    fn indices(&self) -> Indices<'_> {
        match self {
            Self::Prefix(len) => Indices::Prefix(*len),
            Self::Sparse(indices) => Indices::Sparse(indices),
            Self::Bitmap(bitmap) => Indices::Bitmap(&bitmap.words),
        }
    }
}

#[derive(Debug)]
pub(super) struct Bitmap {
    len: usize,
    words: Box<[u64]>,
    end_ranks: Box<[u32]>,
}

impl Bitmap {
    fn new(len: usize, words: Vec<u64>) -> Self {
        let mut total = 0;
        let end_ranks = words
            .chunks(CHECKPOINT_WORDS)
            .map(|chunk| {
                total += chunk.iter().map(|word| word.count_ones()).sum::<u32>();
                total
            })
            .collect();
        Self {
            len,
            words: words.into_boxed_slice(),
            end_ranks,
        }
    }

    fn select(&self, rank: usize) -> usize {
        let block = self.end_ranks.partition_point(|&end| end as usize <= rank);
        let mut rank = rank;
        if block != 0 {
            rank -= self.end_ranks[block - 1] as usize;
        }
        let mut word_index = block * CHECKPOINT_WORDS;
        loop {
            let mut word = self.words[word_index];
            let count = word.count_ones() as usize;
            if rank < count {
                for _ in 0..rank {
                    word &= word - 1;
                }
                return word_index * WORD_BITS + word.trailing_zeros() as usize;
            }
            rank -= count;
            word_index += 1;
        }
    }
}

pub(super) enum Indices<'a> {
    Prefix(usize),
    Sparse(&'a [u16]),
    Bitmap(&'a [u64]),
}

impl Indices<'_> {
    pub(super) fn try_each(self, mut visit: impl FnMut(usize) -> Result<()>) -> Result<()> {
        match self {
            Self::Prefix(len) => {
                for index in 0..len {
                    visit(index)?;
                }
            }
            Self::Sparse(indices) => {
                for &index in indices {
                    visit(usize::from(index))?;
                }
            }
            Self::Bitmap(words) => {
                for (word_index, &word) in words.iter().enumerate() {
                    let mut word = word;
                    while word != 0 {
                        visit(word_index * WORD_BITS + word.trailing_zeros() as usize)?;
                        word &= word - 1;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) struct HitBuilder {
    len: usize,
    capacity: usize,
    storage: Storage,
}

enum Storage {
    Prefix,
    Sparse(Vec<u16>),
    Bitmap(Vec<u64>),
}

impl HitBuilder {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            len: 0,
            capacity,
            storage: Storage::Prefix,
        }
    }

    #[inline]
    pub(super) fn push(&mut self, index: usize) {
        let word_count = self.capacity.div_ceil(WORD_BITS);
        let sparse_limit = word_count * (size_of::<u64>() / size_of::<u16>());
        if matches!(self.storage, Storage::Prefix) {
            if self.len == index {
                self.len += 1;
                return;
            }
            self.storage = if self.len < sparse_limit {
                Storage::Sparse((0..self.len as u16).collect())
            } else {
                let mut words = vec![0; word_count];
                let full_words = self.len / WORD_BITS;
                words[..full_words].fill(u64::MAX);
                if !self.len.is_multiple_of(WORD_BITS) {
                    words[full_words] = (1u64 << (self.len % WORD_BITS)) - 1;
                }
                Storage::Bitmap(words)
            };
        }
        if let Storage::Sparse(indices) = &self.storage
            && self.len == sparse_limit
        {
            let mut words = vec![0; word_count];
            for &existing in indices {
                let existing = usize::from(existing);
                words[existing / WORD_BITS] |= 1 << (existing % WORD_BITS);
            }
            self.storage = Storage::Bitmap(words);
        }
        match &mut self.storage {
            Storage::Prefix => unreachable!("a noncontiguous insertion requires storage"),
            Storage::Sparse(indices) => indices.push(index as u16),
            Storage::Bitmap(words) => words[index / WORD_BITS] |= 1 << (index % WORD_BITS),
        }
        self.len += 1;
    }

    pub(super) fn push_word(&mut self, word_index: usize, mut mask: u64) {
        let start = word_index * WORD_BITS;
        if mask == u64::MAX && self.len == start && matches!(self.storage, Storage::Prefix) {
            self.len += WORD_BITS;
            return;
        }
        while mask != 0 {
            if let Storage::Bitmap(words) = &mut self.storage {
                words[word_index] |= mask;
                self.len += mask.count_ones() as usize;
                break;
            }
            self.push(start + mask.trailing_zeros() as usize);
            mask &= mask - 1;
        }
    }

    pub(super) fn finish(self) -> Hits {
        match self.storage {
            Storage::Prefix => Hits::Prefix(self.len),
            Storage::Sparse(indices) => Hits::Sparse(indices.into()),
            Storage::Bitmap(words) => Hits::Bitmap(Arc::new(Bitmap::new(self.len, words))),
        }
    }
}
