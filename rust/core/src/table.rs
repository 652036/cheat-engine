//! Inert Cheat Engine address tables for immutable snapshots.

mod address;
mod batch;
pub use batch::*;
mod metadata;
mod tree;
pub use metadata::*;
pub use tree::{RecordMove, RecordOffset};
mod xml;

pub(crate) use xml::{escape_xml, ignored_xml_markup, read_xml_file};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(crate) use address::add_offset;
pub use address::{Address, AddressBase, MAX_POINTER_OFFSETS, ModuleMap, parse_address_offset};

use crate::{Error, Patch, Result, Snapshot, StructureLayout, ValueType, save_bytes};

pub const CT_VERSION: u32 = 45;
pub const MAX_CT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_TABLE_ENTRIES: usize = 20_000;
pub const MAX_TABLE_DEPTH: usize = 64;
pub const MAX_TABLE_CELL_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    pub entries: Vec<TableEntry>,
    pub symbols: BTreeMap<String, Address>,
    pub comments: String,
    pub structures: Vec<StructureLayout>,
    /// A lossy import is never written over its source. This follows edits,
    /// copy-on-write review and undo/redo, and is not serialized in the CT.
    pub source: TableSource,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableSource {
    protected: BTreeSet<PathBuf>,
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
    pub metadata: RecordMeta,
    pub children: Vec<TableEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableImport {
    pub table: Table,
    pub warnings: Vec<String>,
}

/// Never publish an incomplete CT/CSX over a protected source or alias.
pub(crate) fn check_xml_destination(
    source: &Path,
    path: &Path,
    overwrite: bool,
    warning: &str,
) -> Result<()> {
    match crate::same_destination(source, path) {
        Ok(true) => Err(invalid(warning)),
        Ok(false) => Ok(()),
        // The source directory may have moved since opening the file.
        // save_bytes still enforces no-clobber at the destination.
        Err(Error::Io(error)) if !overwrite && error.kind() == std::io::ErrorKind::NotFound => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

impl Table {
    pub fn parse(xml: &str) -> Result<TableImport> {
        xml::parse(xml)
    }

    pub fn load(path: &Path) -> Result<TableImport> {
        let mut import = xml::load(path)?;
        if !import.warnings.is_empty() {
            import.table.source.protected.insert(path.canonicalize()?);
        }
        Ok(import)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        for source in self.protected_sources() {
            check_xml_destination(
                source,
                path,
                overwrite,
                "导入时存在被跳过的字段或条目，请另存新文件以保护原始 CT",
            )?;
        }
        save_bytes(path, self.to_xml()?.as_bytes(), overwrite)
    }

    pub fn to_xml(&self) -> Result<String> {
        xml::write(self)
    }

    pub fn protected_source(&self) -> Option<&Path> {
        self.protected_sources().next()
    }

    /// Every lossy source behind this document, including merged tables.
    pub fn protected_sources(&self) -> impl Iterator<Item = &Path> {
        self.source.protected.iter().map(PathBuf::as_path)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.symbols.is_empty()
            && self.comments.is_empty()
            && self.structures.is_empty()
    }

    /// Depth-first traversal in the order rendered by CE's address list.
    pub fn iter(&self) -> impl Iterator<Item = &TableEntry> {
        let mut stack: Vec<_> = self.entries.iter().rev().collect();
        std::iter::from_fn(move || {
            let next = stack.pop()?;
            stack.extend(next.children.iter().rev());
            Some(next)
        })
    }

    pub fn entry(&self, id: u64) -> Option<&TableEntry> {
        find(&self.entries, id, 1)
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
        entry.format_value(bytes)
    }

    pub fn read_display(
        &self,
        id: u64,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<String> {
        let (entry, address) = self.locate(id, image, pointer_width, modules)?;
        let raw = entry.format_value(image.read(address, entry_type(entry)?.width())?)?;
        Ok(if let Some(dropdown) = self.dropdown_for(entry)? {
            dropdown.display_for(entry, &raw)
        } else {
            raw
        })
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
        self.edit_at(entry, address, old, value)
    }

    fn edit_at(&self, entry: &TableEntry, address: u64, old: &[u8], value: &str) -> Result<Patch> {
        let value = if let Some(list) = self.dropdown_for(entry)? {
            list.edit_value(entry, value, old)?
        } else {
            value
        };
        let bytes = entry.encode_value(value, old)?;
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

    /// Resolve an explicit expression against this table's named symbols
    /// and caller-provided bases. External bases shadow table definitions.
    pub fn resolve_expression(
        &self,
        text: &str,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<u64> {
        self.resolve_inner(
            &Address::parse(text)?,
            image,
            pointer_width,
            modules,
            None,
            &mut Vec::new(),
        )
    }

    fn resolve_inner(
        &self,
        address: &Address,
        image: &dyn address::PointerSource,
        pointer_width: usize,
        modules: &ModuleMap,
        parent: Option<u64>,
        seen: &mut Vec<String>,
    ) -> Result<u64> {
        address.resolve_with(image, pointer_width, parent, |name| {
            if let Some(value) = address::lookup(modules, name)? {
                return Ok(*value);
            }
            if seen.len() >= 32 || seen.iter().any(|other| other.eq_ignore_ascii_case(name)) {
                return Err(invalid("符号引用形成循环或超过 32 层"));
            }
            let target = address::lookup(&self.symbols, name)?
                .ok_or_else(|| Error::Invalid(format!("未定义模块或符号 {name}")))?;
            seen.push(name.to_owned());
            self.resolve_inner(target, image, pointer_width, modules, None, seen)
        })
    }

    fn locate(
        &self,
        id: u64,
        image: &dyn address::PointerSource,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<(&TableEntry, u64)> {
        let mut path = Vec::new();
        let entry = find_path(&self.entries, id, &mut path)
            .ok_or_else(|| Error::Invalid(format!("地址表中没有编号为 {id} 的条目")))?;
        if entry.unresolved_custom() {
            return Err(invalid("自定义类型尚未绑定，请先为条目指定数值格式"));
        }
        let address = entry
            .address
            .as_ref()
            .ok_or_else(|| Error::Invalid(format!("条目 {id} 没有地址")))?;
        let address = self.resolve_ancestry(
            address,
            &path[..path.len() - 1],
            image,
            pointer_width,
            modules,
        )?;
        Ok((entry, address))
    }

    /// Preview an edited address without cloning or modifying the current CT.
    pub fn resolve_draft(
        &self,
        address: &Address,
        parent_id: Option<u64>,
        image: &Snapshot,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<u64> {
        let mut path = Vec::new();
        if let Some(id) = parent_id {
            find_path(&self.entries, id, &mut path).ok_or_else(|| invalid("找不到父条目"))?;
        }
        self.resolve_ancestry(address, &path, image, pointer_width, modules)
    }

    fn resolve_ancestry(
        &self,
        address: &Address,
        ancestors: &[&TableEntry],
        image: &dyn address::PointerSource,
        pointer_width: usize,
        modules: &ModuleMap,
    ) -> Result<u64> {
        let mut parent = None;
        if matches!(address.base, AddressBase::Parent(_)) {
            // Resolve only the ancestry this field depends on. Plain groups and
            // CE's literal zero preserve the nearest addressed ancestor.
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
                parent = Some(self.resolve_inner(
                    address,
                    image,
                    pointer_width,
                    modules,
                    parent,
                    &mut Vec::new(),
                )?);
            }
        }
        self.resolve_inner(
            address,
            image,
            pointer_width,
            modules,
            parent,
            &mut Vec::new(),
        )
    }
}

fn entry_type(entry: &TableEntry) -> Result<ValueType> {
    if entry.unresolved_custom() {
        return Err(invalid("自定义类型尚未绑定，请先为条目指定数值格式"));
    }
    if entry.metadata.unresolved_code_page {
        return Err(invalid("此条目未指定系统代码页，请先在条目类型中选择编码"));
    }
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
        if entry.id == id {
            path.push(entry);
            return Some(entry);
        }
        if !entry.children.is_empty() {
            path.push(entry);
            if let Some(found) = find_path(&entry.children, id, path) {
                return Some(found);
            }
            path.pop();
        }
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
        if !entry.children.is_empty()
            && let Some(child) = find_mut(&mut entry.children, id, depth + 1)
        {
            return Some(child);
        }
    }
    None
}

fn find(entries: &[TableEntry], id: u64, depth: usize) -> Option<&TableEntry> {
    if depth > MAX_TABLE_DEPTH {
        return None;
    }
    for entry in entries {
        if entry.id == id {
            return Some(entry);
        }
        if !entry.children.is_empty()
            && let Some(found) = find(&entry.children, id, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}
