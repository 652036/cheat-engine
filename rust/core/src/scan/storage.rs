pub(super) mod workspace;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;

use crc32fast::Hasher;

use crate::memory::{open_regular, save_with};
use crate::{Error, Kind, MAX_SNAPSHOT_LEN, Result, Snapshot, ValueType};

use super::candidates::{Candidates, TILE_MAX_RECORD_BYTES, TILE_SIZE};
use super::mixed::{NUMERIC_KINDS, checked_count};
use super::{Grid, Scan, Search, SearchFamily};

// Little-endian: magic and version, optional type, shared snapshot metadata,
// each lane's metadata, compact result tiles, raw snapshots, then CRC-32.
const MAGIC: &[u8; 8] = b"CESCAN\x1a\n";
const SINGLE: u16 = 1;
const MIXED: u16 = 2;
const BIT_OFFSETS: u16 = 3;
const TEXT_ENCODINGS: u16 = 4;
const GROUP: u16 = 5;
const BIT_HEADER_LEN: usize = 34 + 8 * 34;
const TEXT_HEADER_LEN: usize = 34 + 2 * 34;
const SINGLE_HEADER_LEN: usize = 68;
const MIXED_HEADER_LEN: usize = 202;
const CHECKSUM_LEN: usize = 4;
// These IDs are part of the on-disk format. Append new encodings only.
const TYPES: [Kind; 20] = [
    Kind::U8,
    Kind::U16,
    Kind::U32,
    Kind::U64,
    Kind::I8,
    Kind::I16,
    Kind::I32,
    Kind::I64,
    Kind::F32,
    Kind::F64,
    Kind::Utf8,
    Kind::Utf16,
    Kind::Bytes,
    Kind::Bits,
    Kind::Group,
    Kind::CodePage(crate::LegacyEncoding::Gbk),
    Kind::CodePage(crate::LegacyEncoding::Gb18030),
    Kind::CodePage(crate::LegacyEncoding::Big5),
    Kind::CodePage(crate::LegacyEncoding::Windows1252),
    Kind::CodePage(crate::LegacyEncoding::ShiftJis),
];
const MAX_FILE_LEN: usize = MAX_SNAPSHOT_LEN
    + MAX_SNAPSHOT_LEN.div_ceil(TILE_SIZE) * TILE_MAX_RECORD_BYTES * 8
    + BIT_HEADER_LEN
    + crate::value::MAX_VALUE_TEXT_LEN
    + 5
    + CHECKSUM_LEN;

pub(super) fn save(scan: &Scan, path: &Path, overwrite: bool) -> Result<()> {
    save_lanes(std::slice::from_ref(scan), SINGLE, path, overwrite)
}

pub(super) fn save_search(scan: &Search, path: &Path, overwrite: bool) -> Result<()> {
    let version = match scan.family() {
        SearchFamily::Single(_) => SINGLE,
        SearchFamily::Numeric => MIXED,
        SearchFamily::BitOffsets => BIT_OFFSETS,
        SearchFamily::TextEncodings => TEXT_ENCODINGS,
    };
    save_lanes(scan.lanes(), version, path, overwrite)
}

fn save_lanes(scans: &[Scan], version: u16, path: &Path, overwrite: bool) -> Result<()> {
    let group = scans[0]
        .group
        .as_ref()
        .and_then(crate::Pattern::group_source);
    let version = if group.is_some() { GROUP } else { version };
    let (shared, snapshots) = Shared::from_scan(&scans[0]);
    shared.validate()?;
    let lanes = scans.iter().map(Lane::from_scan).collect::<Vec<_>>();
    validate_lanes(&shared, &lanes, version)?;
    save_with(path, overwrite, |file| {
        let mut output = Checked {
            inner: BufWriter::new(file),
            hash: Hasher::new(),
        };
        output.write_all(MAGIC)?;
        output.write_all(&version.to_le_bytes())?;
        if version != MIXED {
            for scan in scans {
                write_type(&mut output, scan.ty)?;
            }
        }
        if let Some((expression, case_sensitive)) = group {
            output.write_all(&[u8::from(case_sensitive)])?;
            output.write_all(&(expression.len() as u32).to_le_bytes())?;
            output.write_all(expression.as_bytes())?;
        }
        shared.write(&mut output)?;
        for lane in &lanes {
            lane.write(&mut output)?;
        }
        for scan in scans {
            scan.candidates.write_storage(&mut output)?;
        }
        for snapshot in snapshots {
            output.write_all(snapshot.bytes())?;
        }
        output
            .inner
            .write_all(&output.hash.finalize().to_le_bytes())?;
        output.inner.flush()?;
        Ok(())
    })
}

pub(super) fn load(path: &Path) -> Result<Scan> {
    match load_file(path, false)? {
        Search::Single(scan) => Ok(scan),
        _ => Err(invalid("多类型扫描文件需要使用 Search 加载")),
    }
}

pub(super) fn load_search(path: &Path) -> Result<Search> {
    load_file(path, true)
}

fn load_file(path: &Path, allow_mixed: bool) -> Result<Search> {
    let file = open_regular(path)?;
    let file_len = file.metadata()?.len();
    let bound = (SINGLE_HEADER_LEN + CHECKSUM_LEN) as u64..=MAX_FILE_LEN as u64;
    if !bound.contains(&file_len) {
        return Err(invalid("扫描文件大小超出允许范围或内容不完整"));
    }
    let mut input = Checked {
        inner: BufReader::new(file),
        hash: Hasher::new(),
    };
    if &read::<8>(&mut input)? != MAGIC {
        return Err(invalid("此文件不是有效的扫描文件"));
    }
    let version = u16::from_le_bytes(read(&mut input)?);
    let mut group = None;
    let (types, header_len) = match version {
        GROUP => {
            let ty = read_type(&mut input)?;
            let [flag] = read(&mut input)?;
            let len = u32::from_le_bytes(read(&mut input)?) as usize;
            if ty.kind() != Kind::Group
                || flag > 1
                || len > crate::value::MAX_VALUE_TEXT_LEN
                || len as u64 > file_len
            {
                return Err(invalid("扫描文件的分组条件无效"));
            }
            let mut bytes = vec![0u8; len];
            input.read_exact(&mut bytes)?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| invalid("分组条件不是有效的 UTF-8"))?;
            let pattern = crate::Pattern::parse(Kind::Group, text, flag == 1)?;
            if pattern.ty() != ty {
                return Err(invalid("扫描文件的分组宽度不一致"));
            }
            group = Some(pattern);
            (vec![ty], SINGLE_HEADER_LEN + 5 + len)
        }
        SINGLE => (vec![read_type(&mut input)?], SINGLE_HEADER_LEN),
        MIXED if allow_mixed => (
            NUMERIC_KINDS
                .iter()
                .map(|&kind| ValueType::new(kind, 0))
                .collect::<Result<Vec<_>>>()?,
            MIXED_HEADER_LEN,
        ),
        BIT_OFFSETS | TEXT_ENCODINGS if allow_mixed => {
            let (count, header) = if version == BIT_OFFSETS {
                (8, BIT_HEADER_LEN)
            } else {
                (2, TEXT_HEADER_LEN)
            };
            (
                (0..count)
                    .map(|_| read_type(&mut input))
                    .collect::<Result<Vec<_>>>()?,
                header,
            )
        }
        MIXED | BIT_OFFSETS | TEXT_ENCODINGS => {
            return Err(invalid("多类型扫描文件需要使用 Search 加载"));
        }
        _ => return Err(invalid("此扫描文件版本不受支持")),
    };
    let shared = Shared::read(&mut input)?;
    shared.validate()?;
    let lanes = types
        .into_iter()
        .map(|ty| Lane::read(&mut input, ty))
        .collect::<Result<Vec<_>>>()?;
    validate_lanes(&shared, &lanes, version)?;
    let tiles_len = lanes.iter().map(|lane| lane.tile_bytes).sum::<usize>();
    let total = header_len + CHECKSUM_LEN + tiles_len + shared.bytes_len * shared.count;
    if file_len != total as u64 {
        return Err(invalid("扫描文件的实际大小与记录不符"));
    }
    let candidates = lanes
        .iter()
        .map(|lane| lane.read_candidates(&mut input))
        .collect::<Result<Vec<_>>>()?;
    let snapshots = shared.read_snapshots(&mut input)?;
    let expected = input.hash.finalize();
    let actual = u32::from_le_bytes(read(&mut input.inner)?);
    if actual != expected || input.inner.read(&mut [0])? != 0 {
        return Err(invalid("扫描文件校验失败"));
    }
    let [current, first, baseline] = shared.roles;
    let mut scans = lanes
        .into_iter()
        .zip(candidates)
        .map(|(lane, candidates)| Scan {
            group: group.clone(),
            grid: lane.grid,
            candidates: Arc::new(candidates),
            ty: lane.ty,
            image: snapshots[current].clone(),
            first: snapshots[first].clone(),
            previous: snapshots[baseline].clone(),
            round: shared.round,
        });
    if matches!(version, SINGLE | GROUP) {
        Ok(Search::Single(scans.next().unwrap()))
    } else {
        Ok(Search::from_parallel(scans.collect()))
    }
}

struct Shared {
    base: u64,
    bytes_len: usize,
    count: usize,
    roles: [usize; 3],
    round: usize,
}

impl Shared {
    fn from_scan(scan: &Scan) -> (Self, Vec<&Snapshot>) {
        let mut snapshots: Vec<&Snapshot> = Vec::with_capacity(3);
        let roles = [&scan.image, &scan.first, &scan.previous].map(|snapshot| {
            if let Some(index) = snapshots.iter().position(|item| {
                std::ptr::eq(item.bytes(), snapshot.bytes()) || item.bytes() == snapshot.bytes()
            }) {
                index
            } else {
                let index = snapshots.len();
                snapshots.push(snapshot);
                index
            }
        });
        let metadata = Self {
            base: scan.image.base(),
            bytes_len: scan.image.len(),
            count: snapshots.len(),
            roles,
            round: scan.round,
        };
        (metadata, snapshots)
    }

    fn write(&self, output: &mut impl Write) -> Result<()> {
        output.write_all(&self.base.to_le_bytes())?;
        output.write_all(&(self.bytes_len as u32).to_le_bytes())?;
        let [current, first, baseline] = self.roles.map(|index| index as u8);
        output.write_all(&[self.count as u8, current, first, baseline])?;
        output.write_all(&(self.round as u64).to_le_bytes())?;
        Ok(())
    }

    fn read(input: &mut impl Read) -> Result<Self> {
        let base = u64::from_le_bytes(read(input)?);
        let bytes_len = u32::from_le_bytes(read(input)?) as usize;
        let [count, current, first, baseline] = read(input)?.map(usize::from);
        let round = usize::try_from(u64::from_le_bytes(read(input)?))
            .map_err(|_| invalid("扫描轮次超出支持范围"))?;
        Ok(Self {
            base,
            bytes_len,
            count,
            roles: [current, first, baseline],
            round,
        })
    }

    fn validate(&self) -> Result<()> {
        if !(1..=3).contains(&self.count)
            || self.bytes_len == 0
            || self.bytes_len > MAX_SNAPSHOT_LEN / self.count
        {
            return Err(invalid(
                "扫描文件最多可容纳三个快照，总大小不可超过 512 MiB",
            ));
        }
        if self.base.checked_add((self.bytes_len - 1) as u64).is_none()
            || self.roles.iter().any(|&index| index >= self.count)
            || (0..self.count).any(|index| !self.roles.contains(&index))
            || self.round == 0
            || (self.round == 1 && self.count != 1)
        {
            return Err(invalid("扫描文件的快照布局或轮次无效"));
        }
        Ok(())
    }

    fn read_snapshots(&self, input: &mut impl Read) -> Result<Vec<Snapshot>> {
        let mut snapshots = Vec::with_capacity(self.count);
        for _ in 0..self.count {
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(self.bytes_len)
                .map_err(|error| Error::Invalid(format!("无法为快照分配内存：{error}")))?;
            bytes.resize(self.bytes_len, 0);
            input.read_exact(&mut bytes)?;
            snapshots.push(Snapshot::new(self.base, bytes)?);
        }
        Ok(snapshots)
    }
}

struct Lane {
    ty: ValueType,
    grid: Grid,
    hits: usize,
    tiles: usize,
    tile_bytes: usize,
}

impl Lane {
    fn from_scan(scan: &Scan) -> Self {
        let (tiles, tile_bytes) = scan.candidates.storage_len();
        Self {
            ty: scan.ty,
            grid: scan.grid,
            hits: scan.len(),
            tiles,
            tile_bytes,
        }
    }

    fn write(&self, output: &mut impl Write) -> Result<()> {
        output.write_all(&(self.grid.first as u32).to_le_bytes())?;
        output.write_all(&self.grid.stride.to_le_bytes())?;
        for value in [self.grid.count, self.hits, self.tiles, self.tile_bytes] {
            output.write_all(&(value as u32).to_le_bytes())?;
        }
        Ok(())
    }

    fn read(input: &mut impl Read, ty: ValueType) -> Result<Self> {
        let grid = Grid {
            first: u32::from_le_bytes(read(input)?) as usize,
            stride: u64::from_le_bytes(read(input)?),
            count: u32::from_le_bytes(read(input)?) as usize,
        };
        Ok(Self {
            ty,
            grid,
            hits: u32::from_le_bytes(read(input)?) as usize,
            tiles: u32::from_le_bytes(read(input)?) as usize,
            tile_bytes: u32::from_le_bytes(read(input)?) as usize,
        })
    }

    fn validate(&self, snapshot_len: usize) -> Result<()> {
        let grid = self.grid;
        if grid.count == 0 {
            if grid.first != 0 || grid.stride != 1 {
                return Err(invalid("扫描文件中的空地址范围无效"));
            }
        } else {
            let largest = ((grid.count - 1) as u64)
                .checked_mul(grid.stride)
                .and_then(|delta| delta.checked_add(grid.first as u64))
                .and_then(|offset| offset.checked_add(self.ty.width() as u64));
            if (grid.stride == 0 && grid.count > 1)
                || largest.is_none_or(|end| end > snapshot_len as u64)
            {
                return Err(invalid("扫描文件中的地址范围超出快照边界"));
            }
        }
        if self.tiles > grid.count.div_ceil(TILE_SIZE)
            || self.tile_bytes > self.tiles * TILE_MAX_RECORD_BYTES
            || self.hits > grid.count
        {
            return Err(invalid("扫描文件中的结果数量无效"));
        }
        Ok(())
    }

    fn read_candidates(&self, input: &mut impl Read) -> Result<Candidates> {
        let mut data = input.take(self.tile_bytes as u64);
        let candidates =
            Candidates::read_storage(&mut data, self.grid.count, self.hits, self.tiles)?;
        if data.limit() != 0 {
            return Err(invalid("扫描文件的结果区段大小无效"));
        }
        Ok(candidates)
    }
}

fn validate_lanes(shared: &Shared, lanes: &[Lane], version: u16) -> Result<()> {
    for lane in lanes {
        lane.validate(shared.bytes_len)?;
    }
    if matches!(version, SINGLE | GROUP) {
        return Ok(());
    }
    let valid = match version {
        MIXED => lanes.iter().map(|lane| lane.ty.kind()).eq(NUMERIC_KINDS),
        BIT_OFFSETS => {
            lanes.len() == 8
                && lanes.iter().enumerate().all(|(index, lane)| {
                    lane.ty.kind() == Kind::Bits
                        && lane.ty.bit_start() as usize == index
                        && lane.ty.len() == lanes[0].ty.len()
                })
        }
        TEXT_ENCODINGS => lanes
            .iter()
            .map(|lane| lane.ty.kind())
            .eq([Kind::Utf8, Kind::Utf16]),
        _ => false,
    };
    if !valid {
        return Err(invalid("扫描文件中的类型组合无效"));
    }
    checked_count(lanes.iter().map(|lane| lane.grid.count))?;
    let Some(common) = lanes
        .iter()
        .map(|lane| lane.grid)
        .find(|grid| grid.count > 0)
    else {
        return Ok(());
    };
    // Across all widths there must be a common inclusive end address capable
    // of producing the saved slot counts for their shared address alignment.
    let (mut lo, mut hi) = (0, shared.bytes_len as u64 - 1);
    for lane in lanes {
        let grid = lane.grid;
        let width = lane.ty.width() as u64;
        if grid.count == 0 {
            let upper = (common.first as u64 + width)
                .checked_sub(2)
                .ok_or_else(|| invalid("扫描文件中的地址范围不一致"))?;
            hi = hi.min(upper);
        } else {
            if grid.first != common.first || grid.stride != common.stride {
                return Err(invalid("多类型扫描的起址或对齐方式不一致"));
            }
            let last_end = grid.offset(grid.count - 1) as u64 + width - 1;
            lo = lo.max(last_end);
            if grid.stride != 0 {
                hi = hi.min(last_end.saturating_add(grid.stride - 1));
            }
        }
    }
    if lo > hi {
        return Err(invalid("多类型扫描的范围不一致"));
    }
    Ok(())
}

// A type record stays six bytes. Native IDs 0..19 and their bit offset
// retain the original layout. Custom IDs use their numeric storage ID,
// flag 7 for a definition, flag 4 for big endian, then decimal places.
// The stored width is checked independently for both forms.
const CUSTOM: u8 = 0x80;
const BIG_ENDIAN: u8 = 0x10;

fn write_type(output: &mut impl Write, ty: ValueType) -> Result<()> {
    let mut id = TYPES
        .iter()
        .position(|&kind| kind == ty.kind().storage_kind())
        .ok_or_else(|| invalid("此扫描文件版本不支持该值类型"))? as u8;
    let parameter = match ty.kind() {
        Kind::Custom(format) => {
            id |= CUSTOM;
            if format.is_big_endian() {
                id |= BIG_ENDIAN;
            }
            format.decimals()
        }
        _ => ty.bit_start(),
    };
    output.write_all(&[id, parameter])?;
    output.write_all(&(ty.len() as u32).to_le_bytes())?;
    Ok(())
}

fn read_type(input: &mut impl Read) -> Result<ValueType> {
    let [id, parameter] = read(input)?;
    let custom = id & CUSTOM != 0;
    let base = if custom {
        id & !(CUSTOM | BIG_ENDIAN)
    } else {
        id
    };
    let kind = *TYPES
        .get(usize::from(base))
        .ok_or_else(|| invalid("扫描文件中的值类型无效"))?;
    let len = u32::from_le_bytes(read(input)?) as usize;
    let ty = if custom {
        let format = crate::NumericFormat::new(kind, id & BIG_ENDIAN != 0, parameter)?;
        ValueType::new(Kind::Custom(format), len)?
    } else if kind == Kind::Bits {
        ValueType::bits(parameter, len)?
    } else {
        ValueType::new(kind, len)?
    };
    if ty.len() != len || (!custom && ty.bit_start() != parameter) {
        return Err(invalid("扫描文件中的值宽度或起始位无效"));
    }
    Ok(ty)
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.into())
}

fn read<const N: usize>(input: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

struct Checked<T> {
    inner: T,
    hash: Hasher,
}

impl<T: Read> Read for Checked<T> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let size = self.inner.read(buffer)?;
        self.hash.update(&buffer[..size]);
        Ok(size)
    }
}

impl<T: Write> Write for Checked<T> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let size = self.inner.write(buffer)?;
        self.hash.update(&buffer[..size]);
        Ok(size)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
