//! Bounded lookup of symbol tables embedded in the user's file.
//! No debug servers, symbol paths or other files are consulted.

use super::{BinaryInfo, BinarySection, MAX_SECTION_NAME_BYTES};
use crate::{Error, MAX_SNAPSHOT_LEN, Result, Snapshot};
use object::{BinaryFormat, Object, ObjectSection, ObjectSymbol, SymbolKind};
use serde::Serialize;
use std::collections::HashSet;

pub const MAX_BINARY_SYMBOLS: usize = 32_768;
const MAX_SYMBOL_NAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_SYMBOL_RECORDS: usize = 262_144;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinarySymbol {
    pub name: String,
    pub kind: String,
    pub address: u64,
    pub size: u64,
    pub file_offset: Option<u64>,
    pub dynamic: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BinarySymbols {
    pub entries: Vec<BinarySymbol>,
    pub truncated: bool,
    pub omitted_names: usize,
}

#[derive(Default)]
struct Collector<'data> {
    symbols: BinarySymbols,
    seen: HashSet<(u64, Option<u64>, &'data [u8])>,
    records: usize,
    raw_bytes: usize,
    display_bytes: usize,
    malformed: usize,
}

impl<'data> Collector<'data> {
    fn full(&mut self) -> bool {
        self.records += 1;
        self.symbols.truncated |=
            self.records > MAX_SYMBOL_RECORDS || self.symbols.entries.len() >= MAX_BINARY_SYMBOLS;
        self.symbols.truncated
    }

    fn record(&mut self, raw: object::Result<&'data [u8]>, mut symbol: BinarySymbol) {
        let Ok(name) = raw else {
            // Unterminated names may each force the parser to examine the entire
            // string table. Give malformed records a separate, small budget.
            self.malformed += 1;
            self.symbols.omitted_names += 1;
            self.symbols.truncated |= self.malformed >= 8;
            return;
        };
        self.raw_bytes += name.len();
        if self.raw_bytes > MAX_SYMBOL_NAME_BYTES * 2 {
            self.symbols.truncated = true;
            return;
        }
        if name.is_empty() || name.len() > MAX_SECTION_NAME_BYTES {
            self.symbols.omitted_names += 1;
            return;
        }
        if !self.seen.insert((symbol.address, symbol.file_offset, name)) {
            return;
        }
        symbol.name = super::display_name(name);
        self.display_bytes += symbol.name.len();
        if self.display_bytes > MAX_SYMBOL_NAME_BYTES {
            self.symbols.truncated = true;
            return;
        }
        self.symbols.entries.push(symbol);
    }

    fn pe_exports(
        &mut self,
        data: &'data [u8],
        table: object::read::pe::ExportTable<'data>,
    ) -> Result<()> {
        let mut info = super::inspect_binary(data)?;
        info.sections
            .retain(|section| section.offset_for_address(section.address).is_some());
        info.sections
            .sort_unstable_by_key(|section| section.address);
        let mut max_end = 0;
        let ends: Vec<_> = info
            .sections
            .iter()
            .map(|section| {
                let len = section.file_size.unwrap_or_default().min(section.size);
                max_end = max_end.max(section.address + (len - 1));
                max_end
            })
            .collect();
        for (pointer, index) in table.name_iter() {
            if self.full() {
                break;
            }
            let rva = table
                .address_by_index(index.into())
                .map_err(|_| Error::Invalid("PE 导出表索引超出范围".into()))?;
            if rva == 0 || table.is_forward(rva) {
                continue;
            }
            let address = info
                .image_base
                .checked_add(u64::from(rva))
                .ok_or_else(|| Error::Invalid("PE 导出虚拟地址溢出".into()))?;
            let end = info
                .sections
                .partition_point(|section| section.address <= address);
            let file_offset = if end == 0 || (end >= 2 && ends[end - 2] >= address) {
                None
            } else {
                info.sections[end - 1].offset_for_address(address)
            };
            self.record(
                table.name_from_pointer(pointer),
                BinarySymbol {
                    name: String::new(),
                    kind: "Export".into(),
                    address,
                    size: 0,
                    file_offset,
                    dynamic: true,
                },
            );
        }
        Ok(())
    }
}

pub fn inspect_symbols(data: &[u8]) -> Result<BinarySymbols> {
    if data.len() > MAX_SNAPSHOT_LEN {
        return Err(Error::Invalid("二进制文件超出 512 MiB 上限".into()));
    }
    let file = object::File::parse(data)
        .map_err(|error| Error::Invalid(format!("无法解析文件中的符号（{error}）")))?;
    if !matches!(
        file.format(),
        BinaryFormat::Elf | BinaryFormat::Pe | BinaryFormat::MachO
    ) {
        return Err(Error::Invalid("暂不支持此二进制文件格式".into()));
    }
    let mut collector = Collector::default();
    let exports = match &file {
        object::File::Pe32(pe) => pe.export_table(),
        object::File::Pe64(pe) => pe.export_table(),
        _ => Ok(None),
    }
    .map_err(|error| Error::Invalid(format!("无法读取 PE 内置导出表（{error}）")))?;
    if let Some(table) = exports {
        collector.pe_exports(data, table)?;
    }
    let symbols = file
        .symbols()
        .map(|symbol| (symbol, false))
        .chain(file.dynamic_symbols().map(|symbol| (symbol, true)));
    for (symbol, dynamic) in symbols {
        if collector.full() {
            break;
        }
        if !symbol.is_definition()
            || matches!(symbol.kind(), SymbolKind::Section | SymbolKind::File)
        {
            continue;
        }
        let address = symbol.address();
        let file_offset = symbol
            .section_index()
            .and_then(|index| file.section_by_index(index).ok())
            .and_then(|section| {
                let delta = address.checked_sub(section.address())?;
                let (offset, length) = section.file_range()?;
                let position = offset.checked_add(delta)?;
                (delta < length.min(section.size())
                    && offset.checked_add(length)? <= data.len() as u64)
                    .then_some(position)
            });
        collector.record(
            symbol.name_bytes(),
            BinarySymbol {
                name: String::new(),
                kind: format!("{:?}", symbol.kind()),
                address,
                size: symbol.size(),
                file_offset,
                dynamic,
            },
        );
    }
    let mut result = collector.symbols;
    result.entries.sort_unstable_by(|a, b| {
        (a.address, &a.name, a.file_offset).cmp(&(b.address, &b.name, b.file_offset))
    });
    Ok(result)
}

impl BinarySection {
    /// Virtual address to raw file offset. Do not treat unbacked memory as file data.
    pub fn offset_for_address(&self, address: u64) -> Option<u64> {
        let displacement = address.checked_sub(self.address)?;
        if displacement >= self.file_size?.min(self.size) {
            return None;
        }
        self.file_offset?.checked_add(displacement)
    }

    /// File padding, virtual-only data and headers have no section byte address.
    pub fn address_for_offset(&self, offset: u64) -> Option<u64> {
        let displacement = offset.checked_sub(self.file_offset?)?;
        if displacement >= self.file_size?.min(self.size) {
            return None;
        }
        self.address.checked_add(displacement)
    }

    /// Capture the actual on-disk bytes as a new snapshot based at the section's virtual address.
    pub fn snapshot(&self, data: &[u8]) -> Result<Snapshot> {
        let invalid = || Error::Invalid("节区没有有效的文件数据".into());
        let offset = self.file_offset.ok_or_else(invalid)?;
        let length = self.file_size.ok_or_else(invalid)?.min(self.size);
        let end = offset.checked_add(length).ok_or_else(invalid)?;
        if end > data.len() as u64 || length == 0 || length > MAX_SNAPSHOT_LEN as u64 {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length as usize)
            .map_err(|_| Error::Invalid("无法为节区分配足够的内存".into()))?;
        bytes.extend_from_slice(&data[offset as usize..end as usize]);
        Snapshot::new(self.address, bytes)
    }
}

impl BinaryInfo {
    /// Return only unambiguous section mappings, ignoring file-only header bytes.
    pub fn address_for_offset(&self, offset: u64) -> Result<u64> {
        let mut addresses = self
            .sections
            .iter()
            .filter(|section| section.mapped)
            .filter_map(|section| section.address_for_offset(offset));
        let address = addresses
            .next()
            .ok_or_else(|| Error::Invalid("该文件偏移没有对应的虚拟地址".into()))?;
        if addresses.any(|value| value != address) {
            return Err(Error::Invalid(
                "该文件偏移对应多个虚拟地址，请明确选择节区".into(),
            ));
        }
        Ok(address)
    }

    /// Do not guess a section for a relocatable or otherwise ambiguously mapped address.
    pub fn offset_for_address(&self, address: u64) -> Result<u64> {
        let mut offsets = self
            .sections
            .iter()
            .filter(|section| section.mapped)
            .filter_map(|section| section.offset_for_address(address));
        let offset = offsets
            .next()
            .ok_or_else(|| Error::Invalid("该虚拟地址没有对应的文件字节".into()))?;
        if offsets.any(|value| value != offset) {
            return Err(Error::Invalid(
                "该虚拟地址对应多个节区，请明确选择节区".into(),
            ));
        }
        Ok(offset)
    }
}
