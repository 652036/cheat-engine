//! Inert Cheat Engine address tables for immutable snapshots.

mod address;
mod xml;

pub(crate) use xml::{escape_xml, read_xml_file};

use std::{collections::BTreeSet, path::Path};

pub(crate) use address::add_offset;
pub use address::{Address, AddressBase, MAX_POINTER_OFFSETS, ModuleMap, parse_address_offset};

use crate::{Error, Kind, Number, Patch, Result, Snapshot, ValueType, save_bytes};

pub const CT_VERSION: u32 = 45;
pub const MAX_CT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TABLE_ENTRIES: usize = 20_000;
pub const MAX_TABLE_DEPTH: usize = 64;
pub const MAX_TABLE_CELL_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub entries: Vec<TableEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableEntry {
    pub id: u64,
    pub description: String,
    /// Ordinary groups have no address. Address groups may anchor relative children.
    pub address: Option<Address>,
    /// Groups use `None`, while writable entries have a type and an address.
    pub value_type: Option<ValueType>,
    pub show_hex: bool,
    pub show_binary: bool,
    pub children: Vec<TableEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableImport {
    pub table: Table,
    pub warnings: Vec<String>,
}

impl Table {
    pub fn parse(xml: &str) -> Result<TableImport> {
        xml::parse(xml)
    }

    pub fn load(path: &Path) -> Result<TableImport> {
        xml::load(path)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        save_bytes(path, self.to_xml()?.as_bytes(), overwrite)
    }

    pub fn to_xml(&self) -> Result<String> {
        xml::write(self)
    }

    pub fn entry(&self, id: u64) -> Option<&TableEntry> {
        find_path(&self.entries, id, &mut Vec::new())
    }

    pub fn entry_mut(&mut self, id: u64) -> Option<&mut TableEntry> {
        find_mut(&mut self.entries, id, 1)
    }

    /// Get an unused nonnegative ID representable by the `.CT` format.
    pub fn next_id(&self) -> Result<u64> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<_> = self.entries.iter().collect();
        let mut count = 0;
        while let Some(entry) = stack.pop() {
            count += 1;
            if count >= MAX_TABLE_ENTRIES {
                return Err(Error::Invalid("地址表已达到条目数上限".to_owned()));
            }
            seen.insert(entry.id);
            stack.extend(&entry.children);
        }
        let max_id = i32::MAX as u64;
        match seen.last() {
            None => Ok(0),
            Some(&last) if last < max_id => Ok(last + 1),
            _ => (0..=max_id)
                .find(|id| !seen.contains(id))
                .ok_or_else(|| Error::Invalid("没有可分配的地址表编号".to_owned())),
        }
    }

    pub fn resolve(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<u64> {
        self.locate(id, image, pointer_width, modules)
            .map(|(_, address)| address)
    }

    pub fn read(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<String> {
        let (entry, address) = self.locate(id, image, pointer_width, modules)?;
        let ty = entry_type(entry)?;
        let bytes = image.read(address, ty.width())?;
        if ty.kind() == Kind::Bits && !entry.show_hex && !entry.show_binary {
            match ty.number(bytes)? {
                Number::Int(bits) => Ok(bits.to_string()),
                Number::Float(_) => Err(Error::Invalid("无法读取位字段".to_owned())),
            }
        } else {
            ty.format(bytes, entry.show_hex)
        }
    }

    /// Prepare a checked patch against this snapshot. The caller applies it explicitly.
    pub fn edit_patch(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
        value: &str,
    ) -> Result<Patch> {
        let (entry, address) = self.locate(id, image, pointer_width, modules)?;
        let ty = entry_type(entry)?;
        let old = image.read(address, ty.width())?;
        let bytes = if ty.kind() == Kind::Bits && !entry.show_hex && !entry.show_binary {
            let value = value
                .trim()
                .parse::<u64>()
                .map_err(|_| Error::Invalid("位字段需要无符号十进制数值".to_owned()))?;
            ty.encode(&format!("{value:X}"), old, true)?
        } else {
            ty.encode(value, old, entry.show_hex)?
        };
        Ok(Patch { address, bytes })
    }

    /// Re-resolve a user-selected frozen value on the latest snapshot. Matching
    /// values leave existing bit patterns and text padding intact. Imports never set freezes.
    pub fn freeze_patch(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
        value: &str,
    ) -> Result<Option<Patch>> {
        let patch = self.edit_patch(id, image, pointer_width, modules, value)?;
        let old = image.read(patch.address, patch.bytes.len())?;
        let matches = old == patch.bytes
            || self
                .read(id, image, pointer_width, modules)
                .is_ok_and(|current| current == value);
        Ok((!matches).then_some(patch))
    }

    fn locate(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<(&TableEntry, u64)> {
        let mut path = Vec::new();
        let entry = find_path(&self.entries, id, &mut path)
            .ok_or_else(|| Error::Invalid(format!("地址表中没有编号为 {id} 的条目")))?;
        let address = entry
            .address
            .as_ref()
            .ok_or_else(|| Error::Invalid(format!("条目 {id} 没有地址")))?;
        let mut parent = None;
        if matches!(address.base, AddressBase::Parent(_)) {
            // Resolve only the ancestry this field depends on. Plain groups and
            // CE's literal zero preserve the nearest addressed ancestor.
            let ancestors = &path[..path.len() - 1];
            let start = ancestors
                .iter()
                .rposition(|ancestor| {
                    ancestor.address.as_ref().is_some_and(|address| {
                        matches!(
                            address.base,
                            AddressBase::Absolute(_) | AddressBase::Module { .. }
                        )
                    })
                })
                .unwrap_or(0);
            for address in ancestors[start..]
                .iter()
                .filter_map(|entry| entry.address.as_ref())
                .filter(|address| address.base != AddressBase::ZeroPlaceholder)
            {
                parent = Some(address.resolve(image, pointer_width, modules, parent)?);
            }
        }
        let address = address.resolve(image, pointer_width, modules, parent)?;
        Ok((entry, address))
    }
}

fn entry_type(entry: &TableEntry) -> Result<ValueType> {
    let ty = entry
        .value_type
        .ok_or_else(|| Error::Invalid(format!("条目 {} 是分组，没有可读写数值", entry.id)))?;
    if ty.width() > MAX_TABLE_CELL_BYTES {
        return Err(Error::Invalid("单个地址表数值超出 64 KiB 上限".to_owned()));
    }
    Ok(ty)
}

fn find_path<'a>(
    entries: &'a [TableEntry],
    id: u64,
    path: &mut Vec<&'a TableEntry>,
) -> Option<&'a TableEntry> {
    if path.len() >= MAX_TABLE_DEPTH {
        return None;
    }
    for entry in entries {
        path.push(entry);
        if entry.id == id {
            return Some(entry);
        }
        if let Some(found) = find_path(&entry.children, id, path) {
            return Some(found);
        }
        path.pop();
    }
    None
}

fn find_mut(entries: &mut [TableEntry], id: u64, depth: usize) -> Option<&mut TableEntry> {
    if depth > MAX_TABLE_DEPTH {
        return None;
    }
    for entry in entries {
        if entry.id == id {
            return Some(entry);
        }
        if let Some(child) = find_mut(&mut entry.children, id, depth + 1) {
            return Some(child);
        }
    }
    None
}
