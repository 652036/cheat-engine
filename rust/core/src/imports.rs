//! Read-only migration of original Cheat Engine results. All paths come from
//! the caller. Module names and saved memory addresses are never file paths.
mod file;
mod pointer;
mod scan;

pub use file::LegacyFile;
pub use pointer::{
    Compression, MAX_PARTS, ModuleBase, PointerHeader, PointerImport, PointerModule,
    PointerSettings, import_pointers,
};
pub use scan::{SavedScanFormat, ScanImport, ScanSettings, import_scan};

use crate::{Error, Progress, Result, Snapshot};

/// A custom scan name can itself be PTR. Identify the layout by its magic
/// before validating the filename and the remaining header fields.
#[derive(Debug)]
pub enum LegacyHeader {
    Pointers(PointerHeader),
    Scan(SavedScanFormat),
}

impl LegacyHeader {
    pub fn inspect(file: &LegacyFile) -> Result<Self> {
        match file.prefix(1, &Progress::default())?[0] {
            0xce => PointerHeader::load(file).map(Self::Pointers),
            6 => SavedScanFormat::inspect(file).map(Self::Scan),
            _ => Err(invalid("无法识别原版 CE 结果文件标识")),
        }
    }
}

const MAX_ROWS: usize = 1_000_000;
const MAX_DATA: usize = 128 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

fn check_width(image: &Snapshot, width: usize) -> Result<()> {
    match width {
        4 if image.last() > u64::from(u32::MAX) => {
            Err(invalid("32 位地址不能覆盖此快照的地址范围"))
        }
        4 | 8 => Ok(()),
        _ => Err(invalid("宽度只能为 4 或 8 字节")),
    }
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (head, tail) = input
        .split_at_checked(count)
        .ok_or_else(|| invalid("原版 CE 记录不完整"))?;
    *input = tail;
    Ok(head)
}

fn read<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    take(input, N)?
        .try_into()
        .map_err(|_| invalid("记录不完整"))
}

fn byte(input: &mut &[u8]) -> Result<u8> {
    Ok(read::<1>(input)?[0])
}

fn dword(input: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(read(input)?))
}

fn qword(input: &mut &[u8]) -> Result<u64> {
    Ok(u64::from_le_bytes(read(input)?))
}

fn flag(input: &mut &[u8]) -> Result<bool> {
    match byte(input)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid("原版 CE 布尔字段必须是 0 或 1")),
    }
}
