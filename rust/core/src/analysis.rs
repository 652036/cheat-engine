//! Read-only binary metadata and typed views over developer-provided bytes.

mod compare;
mod dump;
mod dump_scan;
mod layouts;
mod managed;
mod references;
mod structure;
mod symbols;
pub use compare::*;
pub use dump::*;
pub use dump_scan::*;
pub use managed::*;
pub use structure::*;
pub use symbols::*;

pub use layouts::*;
pub use references::*;

use std::path::Path;

use iced_x86::{Decoder, DecoderOptions, Formatter, IntelFormatter};
use object::{BinaryFormat, Object, ObjectSection, ObjectSegment};
use serde::Serialize;

use crate::{Error, MAX_SNAPSHOT_LEN, Result, Snapshot, ValueType, table::add_offset};

pub const MAX_BINARY_SECTIONS: usize = 16_384;
pub const MAX_DISASSEMBLY_BYTES: usize = 1024 * 1024;
pub const MAX_DISASSEMBLY_INSTRUCTIONS: usize = 16_384;
const MAX_SECTION_NAME_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinaryInfo {
    pub format: String,
    pub architecture: String,
    pub kind: String,
    pub little_endian: bool,
    pub is_64: bool,
    /// Virtual entry address, or zero if the file lacks a recognized entry.
    pub entry_point: u64,
    /// Base address for relative virtual addresses, as reported by the format.
    pub image_base: u64,
    pub file_size: usize,
    pub sections: Vec<BinarySection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinarySection {
    pub name: String,
    pub address: u64,
    pub size: u64,
    pub file_offset: Option<u64>,
    /// File bytes mapped to this section, excluding file-alignment padding.
    pub file_size: Option<u64>,
    pub kind: String,
    /// Non-allocated ELF metadata has no virtual mapping even if its section address is zero.
    pub mapped: bool,
}

/// Inspect PE, ELF, or thin Mach-O headers and section data ranges.
/// This operation treats the binary as bytes and does not load it as a program.
pub fn inspect_binary(data: &[u8]) -> Result<BinaryInfo> {
    if data.len() > MAX_SNAPSHOT_LEN {
        return Err(Error::Invalid("二进制文件超出 512 MiB 上限".to_owned()));
    }
    let file = object::File::parse(data)
        .map_err(|error| Error::Invalid(format!("无法解析二进制文件头（{error}）")))?;
    let binary_format = file.format();
    let format = match binary_format {
        BinaryFormat::Elf => "ELF",
        BinaryFormat::Pe => "PE",
        BinaryFormat::MachO => "Mach-O",
        _ => return Err(Error::Invalid("暂不支持此二进制文件格式".to_owned())),
    };
    let image_base = file.relative_address_base();
    let entry_point = entry_address(&file, binary_format, image_base)?;
    let mut sections = Vec::new();
    let mut name_bytes = 0;
    for section in file.sections() {
        if sections.len() >= MAX_BINARY_SECTIONS {
            return Err(Error::Invalid("文件节区数量超出上限".to_owned()));
        }
        let index = section.index().0;
        let raw_name = section.name_bytes().map_err(|error| {
            Error::Invalid(format!("无法读取编号为 {index} 的节区名称（{error}）"))
        })?;
        if raw_name.len() > MAX_SECTION_NAME_BYTES {
            return Err(Error::Invalid(format!(
                "编号为 {index} 的节区名称超出长度限制"
            )));
        }
        let name = display_name(raw_name);
        name_bytes += name.len();
        if name_bytes > 4 * 1024 * 1024 {
            return Err(Error::Invalid("节区名称总长度超出 4 MiB 限制".to_owned()));
        }
        let (file_offset, file_size) = match section.file_range() {
            Some((offset, size)) => {
                if !offset
                    .checked_add(size)
                    .is_some_and(|end| end <= data.len() as u64)
                {
                    return Err(Error::Invalid(format!(
                        "编号为 {index} 的节区文件范围超出边界"
                    )));
                }
                (Some(offset), Some(size))
            }
            None => (None, None),
        };
        let address = section.address();
        let size = section.size();
        if (binary_format == BinaryFormat::Pe && address < image_base)
            || address.checked_add(size.saturating_sub(1)).is_none()
        {
            return Err(Error::Invalid(format!("编号为 {index} 的节区地址超出范围")));
        }
        sections.push(BinarySection {
            name,
            address,
            size,
            file_offset,
            file_size,
            kind: format!("{:?}", section.kind()),
            mapped: !matches!(section.flags(),object::SectionFlags::Elf{sh_flags} if sh_flags & u64::from(object::elf::SHF_ALLOC) == 0),
        });
    }
    Ok(BinaryInfo {
        format: format.to_owned(),
        architecture: format!("{:?}", file.architecture()),
        kind: format!("{:?}", file.kind()),
        little_endian: file.is_little_endian(),
        is_64: file.is_64(),
        entry_point,
        image_base,
        file_size: data.len(),
        sections,
    })
}

fn display_name(raw: &[u8]) -> String {
    let mut name = String::with_capacity(raw.len());
    for character in String::from_utf8_lossy(raw).chars() {
        if character.is_control() {
            name.extend(character.escape_default());
        } else {
            name.push(character);
        }
    }
    name
}

fn entry_address(file: &object::File<'_>, format: BinaryFormat, base: u64) -> Result<u64> {
    let entry = file.entry();
    match format {
        BinaryFormat::Pe if entry < base => Err(Error::Invalid("PE 入口地址超出范围".to_owned())),
        BinaryFormat::Pe if entry == base => Ok(0),
        BinaryFormat::MachO if entry != 0 => {
            // LC_MAIN stores a file offset. Translate it through a mapped segment.
            file.segments()
                .find_map(|segment| {
                    let (file_offset, file_size) = segment.file_range();
                    let offset = entry.checked_sub(file_offset)?;
                    if offset >= file_size.min(segment.size()) {
                        return None;
                    }
                    segment.address().checked_add(offset)
                })
                .ok_or_else(|| Error::Invalid("Mach-O 入口文件偏移超出映射段范围".to_owned()))
        }
        _ => Ok(entry),
    }
}

pub fn inspect_binary_file(path: &Path) -> Result<BinaryInfo> {
    let image = Snapshot::load(path, 0)?;
    inspect_binary(image.bytes())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InstructionRow {
    pub address: u64,
    pub bytes: Vec<u8>,
    pub text: String,
    pub valid: bool,
}

/// Decode a bounded range of the given snapshot as x86, in Intel syntax.
/// An invalid or truncated final instruction is shown with its source bytes.
pub fn disassemble(
    image: &Snapshot,
    address: u64,
    bytes: usize,
    bitness: u32,
    max_instructions: usize,
) -> Result<Vec<InstructionRow>> {
    if !matches!(bitness, 32 | 64) {
        return Err(Error::Invalid(
            "x86 指令视图须选择 32 位或 64 位".to_owned(),
        ));
    }
    if bytes == 0 || bytes > MAX_DISASSEMBLY_BYTES {
        return Err(Error::Invalid(
            "指令视图的字节范围须介于 1 字节和 1 MiB 之间".to_owned(),
        ));
    }
    if max_instructions == 0 || max_instructions > MAX_DISASSEMBLY_INSTRUCTIONS {
        return Err(Error::Invalid(format!(
            "指令行数上限须介于 1 和 {MAX_DISASSEMBLY_INSTRUCTIONS} 之间"
        )));
    }
    let data = image.read(address, bytes)?;
    let mut decoder = Decoder::try_with_ip(bitness, data, address, DecoderOptions::NONE)
        .map_err(|error| Error::Invalid(format!("无法初始化 x86 指令视图（{error}）")))?;
    let mut formatter = IntelFormatter::new();
    let mut rows = Vec::new();
    while rows.len() < max_instructions && decoder.can_decode() {
        let start = decoder.position();
        let instruction = decoder.decode();
        let bytes = data[start..decoder.position()].to_vec();
        let valid = !instruction.is_invalid();
        let mut text = String::new();
        if valid {
            formatter.format(&instruction, &mut text);
        } else {
            text.push_str("（无效或不完整的指令）");
        }
        rows.push(InstructionRow {
            address: address + start as u64,
            bytes,
            text,
            valid,
        });
    }
    Ok(rows)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureField {
    pub name: String,
    /// Original CE Customtype name, independent of the numeric definition.
    pub custom_name: Option<String>,
    /// CE pointer metadata, retained separately from its raw storage type.
    pub reference: Option<StructureReference>,
    pub offset: i64,
    pub value_type: ValueType,
    pub show_hex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StructureRow {
    pub name: String,
    pub offset: i64,
    pub address: Option<u64>,
    pub value: Option<String>,
    pub error: Option<String>,
}

pub fn read_structure(image: &Snapshot, base: u64, fields: &[StructureField]) -> Vec<StructureRow> {
    fields
        .iter()
        .map(|field| {
            let mut row = StructureRow {
                name: field.name.clone(),
                offset: field.offset,
                address: None,
                value: None,
                error: None,
            };
            if field.value_type.kind() == crate::Kind::UnboundCustom {
                row.error = Some("自定义类型尚未绑定，请编辑字段指定数值格式".into());
                return row;
            }
            let result = add_offset(base, field.offset).and_then(|address| {
                row.address = Some(address);
                let bytes = image.read(address, field.value_type.width())?;
                field.value_type.format(bytes, field.show_hex)
            });
            match result {
                Ok(value) => row.value = Some(value),
                Err(error) => row.error = Some(error.to_string()),
            }
            row
        })
        .collect()
}
