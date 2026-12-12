//! memscan.pas genericFlush and SaveFirstScan.pas execute. The seven-byte
//! Pascal short string is the only type information stored by these files.
use super::{LegacyFile, MAX_DATA, MAX_ROWS, check_width, dword, flag, invalid, qword, take};
use crate::{Kind, Progress, Result, Search, Snapshot, ValueType};

const MAX_ADDRESS_BYTES: usize = 7 + 8 * MAX_ROWS;
const MAX_REGIONS: usize = 65_536;
const REGION64: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SavedScanFormat {
    Normal,
    Region,
}

impl SavedScanFormat {
    pub fn inspect(addresses: &LegacyFile) -> Result<Self> {
        suffix(addresses, "ADDRESSES")?;
        if addresses.size() > MAX_ADDRESS_BYTES as u64 {
            return Err(invalid("地址文件超过导入限制"));
        }
        Self::parse(&addresses.prefix(7, &Progress::default())?)
    }

    fn parse(header: &[u8]) -> Result<Self> {
        match header {
            b"\x06NORMAL" => Ok(Self::Normal),
            b"\x06REGION" => Ok(Self::Region),
            _ => Err(invalid("地址文件需要原版 NORMAL 或 REGION 短字符串标识")),
        }
    }
}

fn suffix<'a>(file: &'a LegacyFile, role: &str) -> Result<&'a str> {
    file.name()?
        .split_once('.')
        .filter(|(name, suffix)| name.eq_ignore_ascii_case(role) && !suffix.is_empty())
        .map(|(_, suffix)| suffix)
        .ok_or_else(|| invalid(format!("请选择原版 {role}.* 文件")))
}

#[derive(Clone, Copy, Debug)]
pub struct ScanSettings {
    /// The address size of the CE build which wrote the pair.
    pub address_width: usize,
    /// The single, fixed-width numeric interpretation confirmed by the user.
    pub kind: Kind,
    /// REGION has no stored matches. Select new candidates aligned to an
    /// absolute multiple of this many bytes. Must be absent for NORMAL.
    pub region_alignment: Option<u32>,
}

#[derive(Debug)]
pub struct ScanImport {
    pub search: Search,
    pub format: SavedScanFormat,
    pub regions: usize,
    pub verified_bytes: usize,
}

pub fn import_scan(
    image: &Snapshot,
    addresses: &LegacyFile,
    memory: &LegacyFile,
    settings: ScanSettings,
    progress: &Progress,
) -> Result<ScanImport> {
    progress.check()?;
    addresses.require_sibling(memory)?;
    if suffix(addresses, "ADDRESSES")? != suffix(memory, "MEMORY")? {
        return Err(invalid("ADDRESSES 与 MEMORY 的名称后缀必须一致"));
    }
    check_width(image, settings.address_width)?;
    if !settings.kind.is_numeric() {
        return Err(invalid("仅支持已明确指定的单一定长数值类型"));
    }
    let ty = ValueType::new(settings.kind, 0)?;
    let bytes = addresses.read(MAX_ADDRESS_BYTES, progress)?;
    let mut payload = bytes.as_slice();
    let format = SavedScanFormat::parse(take(&mut payload, 7)?)?;
    let (hits, regions) = match format {
        SavedScanFormat::Normal => {
            let width = settings.address_width;
            if settings.region_alignment.is_some() {
                return Err(invalid("NORMAL 已记录匹配地址，不能另设区域对齐"));
            }
            let len = payload.len() / width;
            if !payload.len().is_multiple_of(width) || len > MAX_ROWS {
                return Err(invalid("地址文件包含残缺记录或超过 100 万条地址"));
            }
            if memory.size() != (len * ty.width()) as u64 {
                return Err(invalid(
                    "历史值长度不匹配，请核对地址宽度、数值类型和配对文件",
                ));
            }
            let values = memory.read(MAX_DATA, progress)?;
            let mut hits = Vec::with_capacity(len);
            for (index, value) in values.chunks_exact(ty.width()).enumerate() {
                if index.is_multiple_of(4096) {
                    progress.check()?;
                }
                let address = if width == 4 {
                    u64::from(dword(&mut payload)?)
                } else {
                    qword(&mut payload)?
                };
                if hits.last().is_some_and(|&last| last >= address) {
                    return Err(invalid("原版数值地址必须严格升序、无重复"));
                }
                verify_value(image, address, value)?;
                hits.push(address);
            }
            (hits, 0)
        }
        SavedScanFormat::Region => {
            if settings.address_width != 8 {
                return Err(invalid("REGION 仅支持 64 位 CE 的 32 字节对齐记录"));
            }
            let alignment = settings
                .region_alignment
                .filter(|&n| n > 0)
                .ok_or_else(|| invalid("REGION 必须明确指定非零的绝对地址对齐字节数"))?;
            let count = payload.len() / REGION64;
            if !payload.len().is_multiple_of(REGION64) || !(1..=MAX_REGIONS).contains(&count) {
                return Err(invalid("REGION 区域表为空、残缺或超过 65536 个区域"));
            }
            let data = memory.read(MAX_DATA, progress)?;
            let hits = regions64(
                image,
                payload,
                &data,
                ty.width(),
                u64::from(alignment),
                progress,
            )?;
            (hits, count)
        }
    };
    let search = Search::from_addresses(image.clone(), ty, &hits, progress)?;
    addresses.verify()?;
    memory.verify()?;
    progress.check()?;
    Ok(ScanImport {
        search,
        format,
        regions,
        verified_bytes: memory.size() as usize,
    })
}

fn verify_value(image: &Snapshot, address: u64, stored: &[u8]) -> Result<()> {
    if image.read(address, stored.len())? != stored {
        return Err(invalid(format!(
            "地址 {address:X} 的历史字节与所选快照不符，已取消整次导入"
        )));
    }
    Ok(())
}

fn regions64(
    image: &Snapshot,
    mut payload: &[u8],
    mut data: &[u8],
    width: usize,
    alignment: u64,
    progress: &Progress,
) -> Result<Vec<u64>> {
    let mut previous_last = None;
    let mut hits = Vec::new();
    while !payload.is_empty() {
        progress.check()?;
        let base = qword(&mut payload)?;
        let size = usize::try_from(qword(&mut payload)?).map_err(|_| invalid("区域长度溢出"))?;
        // TMemoryRegion has a Boolean, seven padding bytes and a stale
        // startaddress. TSavedScanHandler rebuilds the file position by sums.
        flag(&mut payload)?;
        take(&mut payload, 15)?;
        if size == 0 || previous_last.is_some_and(|last| base <= last) {
            return Err(invalid("区域必须非空、按地址升序排列且互不重叠"));
        }
        let bytes = take(&mut data, size)?;
        verify_value(image, base, bytes)?;
        // Snapshot::read checked both ends. Never join neighboring regions
        // for candidate construction, including pairs without a gap.
        previous_last = Some(base + (size - 1) as u64);
        let first = (alignment - base % alignment) % alignment;
        if let Some(last) = size.checked_sub(width)
            && first <= last as u64
        {
            let count = ((last as u64 - first) / alignment + 1) as usize;
            if count > MAX_ROWS - hits.len() {
                return Err(invalid("区域候选超过 100 万个，请增大对齐值"));
            }
            for index in 0..count {
                if index.is_multiple_of(4096) {
                    progress.check()?;
                }
                hits.push(base + first + index as u64 * alignment);
            }
        }
    }
    if !data.is_empty() {
        return Err(invalid("MEMORY 长度超过区域表声明的总长度"));
    }
    Ok(hits)
}
