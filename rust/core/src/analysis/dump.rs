//! Lazy, read-only access to captured regions in Windows minidumps and ELF cores.
//! Only the directories and the range explicitly selected by the caller are read.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
    time::SystemTime,
};

use serde::Serialize;

use crate::{Error, MAX_SNAPSHOT_LEN, Result, Snapshot, memory::open_regular};

const MAX_DIRECTORY_ENTRIES: u64 = 65_536;
const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024;
const MEMORY_LIST: u32 = 5;
const MEMORY64_LIST: u32 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DumpKind {
    Minidump,
    Elf32,
    Elf64,
}

impl DumpKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Minidump => "Windows Minidump",
            Self::Elf32 => "ELF Core 32",
            Self::Elf64 => "ELF Core 64",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct DumpRegion {
    /// Virtual address at the start of the captured bytes.
    pub base: u64,
    /// Actual number of bytes present in the dump, never synthetic zero-fill.
    pub len: u64,
    pub file_offset: u64,
    /// Full mapped length for ELF segments; can exceed the captured length.
    pub mapped_len: u64,
    /// ELF PF_R/PF_W/PF_X value, absent when the minidump carries no such data.
    pub flags: Option<u8>,
}

impl DumpRegion {
    pub fn protection(self) -> String {
        let Some(flags) = self.flags else {
            return "—".to_owned();
        };
        [(4, 'r'), (2, 'w'), (1, 'x')]
            .into_iter()
            .map(|(mask, label)| if flags & mask != 0 { label } else { '-' })
            .collect()
    }
}

#[derive(Debug)]
pub struct DumpFile {
    // Keep the original handle. Reopening a pathname here could read a replacement file.
    file: Mutex<File>,
    stamp: Stamp,
    kind: DumpKind,
    regions: Vec<DumpRegion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn read(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            length: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }

    fn validate(&self, file: &File) -> Result<()> {
        if Self::read(file)? != *self {
            return Err(invalid("转储文件已改变，请重新打开"));
        }
        Ok(())
    }
}

impl DumpFile {
    /// Index only the captured ranges. The underlying dump can exceed the snapshot limit.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = open_regular(path)?;
        let stamp = Stamp::read(&file)?;
        let mut reader = Directory {
            file: &mut file,
            length: stamp.length,
            consumed: 0,
            regions: Vec::new(),
        };
        let header = reader.read(0, 32)?;
        let kind = match header.get(..4) {
            Some(b"MDMP") => reader.minidump(&header)?,
            Some(b"\x7FELF") => reader.elf(&header)?,
            _ => return Err(invalid("需要 Windows Minidump 或 ELF Core 文件")),
        };
        let regions = reader.regions;
        if regions.is_empty() {
            return Err(invalid("转储中没有包含实际字节的可读内存段"));
        }
        stamp.validate(&file)?;
        Ok(Self {
            file: Mutex::new(file),
            stamp,
            kind,
            regions,
        })
    }

    pub(super) fn validate_stamp(&self) -> Result<()> {
        let file = self.file.lock().map_err(|_| invalid("转储句柄已失效"))?;
        self.stamp.validate(&file)
    }

    pub fn kind(&self) -> DumpKind {
        self.kind
    }

    pub fn file_size(&self) -> u64 {
        self.stamp.length
    }

    /// In directory order. Descriptors are never coalesced or sorted implicitly.
    pub fn regions(&self) -> &[DumpRegion] {
        &self.regions
    }

    pub fn region(&self, index: usize) -> Result<Snapshot> {
        let region = self.descriptor(index)?;
        self.range(index, 0, region.len)
    }

    pub fn descriptor(&self, index: usize) -> Result<DumpRegion> {
        self.regions
            .get(index)
            .copied()
            .ok_or_else(|| invalid("内存段编号超出范围，编号从 0 开始"))
    }

    /// Extract a bounded subrange. The resulting base includes the byte offset into the segment.
    pub fn range(&self, index: usize, offset: u64, len: u64) -> Result<Snapshot> {
        let region = self.descriptor(index)?;
        if len == 0 || len > MAX_SNAPSHOT_LEN as u64 {
            return Err(invalid("每次读取应为 1 字节至 512 MiB，请指定段内子范围"));
        }
        checked_range(offset, len, region.len)?;
        let mut file = self.file.lock().map_err(|_| invalid("转储句柄已失效"))?;
        self.stamp.validate(&file)?;
        let bytes = read_at(&mut file, region.file_offset + offset, len as usize)?;
        self.stamp.validate(&file)?;
        Snapshot::new(region.base + offset, bytes)
    }
}

fn invalid(reason: &str) -> Error {
    Error::Invalid(reason.to_owned())
}

fn checked_range(offset: u64, len: u64, total: u64) -> Result<()> {
    if offset > total || len > total - offset {
        return Err(invalid("转储数据超出文件或内存段边界"));
    }
    Ok(())
}

fn read_at(file: &mut File, offset: u64, len: usize) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut data = Vec::new();
    data.try_reserve_exact(len)
        .map_err(|_| invalid("无法为转储数据分配内存"))?;
    data.resize(len, 0);
    file.read_exact(&mut data)?;
    Ok(data)
}

struct Directory<'a> {
    file: &'a mut File,
    length: u64,
    consumed: u64,
    regions: Vec<DumpRegion>,
}

impl Directory<'_> {
    fn read(&mut self, offset: u64, len: u64) -> Result<Vec<u8>> {
        checked_range(offset, len, self.length)?;
        if len > MAX_DIRECTORY_BYTES - self.consumed {
            return Err(invalid("转储目录累计读取量超过 16 MiB 限制"));
        }
        self.consumed += len;
        read_at(self.file, offset, len as usize)
    }

    fn push(&mut self, region: DumpRegion) -> Result<()> {
        if region.len > region.mapped_len
            || region.mapped_len > 0 && region.base.checked_add(region.mapped_len - 1).is_none()
        {
            return Err(invalid("转储内存段的映射长度或地址无效"));
        }
        if region.len == 0 {
            return Ok(());
        }
        checked_range(region.file_offset, region.len, self.length)?;
        if self.regions.len() >= MAX_DIRECTORY_ENTRIES as usize {
            return Err(invalid("转储内存段总数超过 65536"));
        }
        self.regions.push(region);
        Ok(())
    }

    fn minidump(&mut self, header: &[u8]) -> Result<DumpKind> {
        if le16(header, 4) != 0xa793 {
            return Err(invalid("无法识别 Minidump 格式版本"));
        }
        let count = count(u64::from(le32(header, 8)))?;
        let address = u64::from(le32(header, 12));
        let directory = self.read(address, count * 12)?;
        let mut seen = [false; 2];
        for stream in directory.as_chunks::<12>().0 {
            let kind = le32(stream, 0);
            let length = u64::from(le32(stream, 4));
            let offset = u64::from(le32(stream, 8));
            if length != 0 {
                checked_range(offset, length, self.length)?;
            }
            let wide = match kind {
                MEMORY_LIST => false,
                MEMORY64_LIST => true,
                _ => continue,
            };
            if std::mem::replace(&mut seen[usize::from(wide)], true) {
                return Err(invalid("Minidump 中有重复的内存目录流"));
            }
            self.memory_list(offset, length, wide)?;
        }
        Ok(DumpKind::Minidump)
    }

    fn memory_list(&mut self, offset: u64, length: u64, wide: bool) -> Result<()> {
        let header_len = if wide { 16 } else { 4 };
        if length < header_len {
            return Err(invalid("Minidump 内存目录头不完整"));
        }
        let header = self.read(offset, header_len)?;
        let (size, mut cursor) = if wide {
            (le64(&header, 0), le64(&header, 8))
        } else {
            (u64::from(le32(&header, 0)), 0)
        };
        let bytes = count(size)? * 16;
        if bytes > length - header_len {
            return Err(invalid("Minidump 内存描述符数量超出目录长度"));
        }
        let entries = self.read(offset + header_len, bytes)?;
        for entry in entries.as_chunks::<16>().0 {
            let base = le64(entry, 0);
            let (len, file_offset) = if wide {
                (le64(entry, 8), cursor)
            } else {
                (u64::from(le32(entry, 8)), u64::from(le32(entry, 12)))
            };
            self.push(DumpRegion {
                base,
                len,
                file_offset,
                mapped_len: len,
                flags: None,
            })?;
            if wide {
                cursor = cursor
                    .checked_add(len)
                    .ok_or_else(|| invalid("Minidump 文件偏移溢出"))?;
            }
        }
        Ok(())
    }

    fn elf(&mut self, header: &[u8]) -> Result<DumpKind> {
        if header[5] != 1 {
            return Err(invalid("仅支持与当前数值解释一致的小端序 ELF Core"));
        }
        if header[6] != 1 || le32(header, 20) != 1 || le16(header, 16) != 4 {
            return Err(invalid("ELF 文件须为版本 1 的 ET_CORE 转储"));
        }
        let wide = match header[4] {
            1 => false,
            2 => true,
            _ => return Err(invalid("无法识别 ELF Core 的位宽")),
        };
        let (header_size, entry_size, section_size, size_at) = if wide {
            (64, 56, 64, 52)
        } else {
            (52, 32, 40, 40)
        };
        let header = self.read(0, header_size)?;
        if le16(&header, size_at) as u64 != header_size
            || le16(&header, size_at + 2) as u64 != entry_size
        {
            return Err(invalid("ELF Core 头或程序头长度不符"));
        }
        let directory = if wide {
            le64(&header, 32)
        } else {
            le32(&header, 28) as u64
        };
        let mut entries = u64::from(le16(&header, size_at + 4));
        if entries == 0xffff {
            // PN_XNUM: the actual program-header count is sh_info of section zero.
            let section = if wide {
                le64(&header, 40)
            } else {
                le32(&header, 32) as u64
            };
            if section == 0 || u64::from(le16(&header, size_at + 6)) != section_size {
                return Err(invalid("ELF Core 缺少扩展程序头数量"));
            }
            let zero = self.read(section, section_size)?;
            entries = u64::from(le32(&zero, if wide { 44 } else { 28 }));
        }
        let headers = self.read(directory, count(entries)? * entry_size)?;
        for entry in headers.chunks_exact(entry_size as usize) {
            if le32(entry, 0) != 1 {
                continue;
            }
            let (file_offset, base, len, mapped_len, flags) = if wide {
                (
                    le64(entry, 8),
                    le64(entry, 16),
                    le64(entry, 32),
                    le64(entry, 40),
                    le32(entry, 4),
                )
            } else {
                (
                    u64::from(le32(entry, 4)),
                    u64::from(le32(entry, 8)),
                    u64::from(le32(entry, 16)),
                    u64::from(le32(entry, 20)),
                    le32(entry, 24),
                )
            };
            if !wide && base + mapped_len > 1u64 << 32 {
                return Err(invalid("ELF 32 位地址超出范围"));
            }
            self.push(DumpRegion {
                base,
                len,
                file_offset,
                mapped_len,
                flags: Some((flags & 7) as u8),
            })?;
        }
        Ok(if wide {
            DumpKind::Elf64
        } else {
            DumpKind::Elf32
        })
    }
}

fn count(value: u64) -> Result<u64> {
    if value > MAX_DIRECTORY_ENTRIES {
        return Err(invalid("目录项数超过 65536"));
    }
    Ok(value)
}

// All callers use fixed offsets into previously size-checked headers and complete records.
fn le16(buffer: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(buffer[offset..offset + 2].try_into().unwrap())
}

fn le32(buffer: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(buffer[offset..offset + 4].try_into().unwrap())
}

fn le64(buffer: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(buffer[offset..offset + 8].try_into().unwrap())
}
