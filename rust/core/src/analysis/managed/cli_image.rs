//! PE/CLI metadata reader. All addresses must resolve unambiguously to bytes
//! in one physical section of the selected file (ECMA-335 II.22–25).

mod signatures;
mod tables;

use super::{
    Budget, MAX_MANAGED_MEMBERS, MAX_MANAGED_TYPES, MAX_NAME, MAX_SIGNATURE, ManagedFile,
    ManagedFormat, ManagedMember, ManagedType, Reader, append, invalid, validate_name,
};
use crate::Result;
use object::{
    File, LittleEndian as LE, pe::IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR, read::pe::SectionTable,
};
use signatures::Names;
use tables::{FIELD, METHOD, NESTED, PARAM, TYPE_DEF, TYPE_REF, TYPE_SPEC, Tables};

impl Reader<'_> {
    fn le16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn le32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn index(&mut self, width: usize) -> Result<usize> {
        Ok(if width == 2 {
            self.le16()? as usize
        } else {
            self.le32()? as usize
        })
    }

    fn compressed(&mut self) -> Result<usize> {
        let first = self.byte()? as usize;
        Ok(match first {
            0..=0x7f => first,
            0x80..=0xbf => ((first & 63) << 8) | self.byte()? as usize,
            0xc0..=0xdf => {
                ((first & 31) << 24)
                    | ((self.byte()? as usize) << 16)
                    | u16::from_be_bytes(self.array()?) as usize
            }
            _ => return Err(invalid(".NET 压缩整数标记无效")),
        })
    }
}

fn map<'a>(bytes: &'a [u8], sections: &SectionTable<'_>, rva: u32, size: u32) -> Result<&'a [u8]> {
    let end = rva
        .checked_add(size)
        .filter(|&end| end > rva)
        .ok_or_else(|| invalid(".NET 目录为空或范围溢出"))?;
    let mut result = None;
    for section in sections.iter() {
        let start = section.virtual_address.get(LE);
        let (_, count) = section.pe_file_range();
        if count == 0 || end <= start || rva.saturating_sub(start) >= count {
            continue;
        }
        let (offset, available) = section
            .pe_file_range_at(rva)
            .ok_or_else(|| invalid(".NET 目录跨越节区"))?;
        if size > available || result.is_some() {
            return Err(invalid(".NET 目录越界或节区映射冲突"));
        }
        result = Some(slice(bytes, offset as usize, size as usize)?);
    }
    result.ok_or_else(|| invalid(".NET 目录没有对应文件字节"))
}

fn slice(data: &[u8], offset: usize, len: usize) -> Result<&[u8]> {
    data.get(offset..)
        .and_then(|rest| rest.get(..len))
        .ok_or_else(|| invalid(".NET 元数据偏移或长度无效"))
}

pub(super) fn parse(data: &[u8]) -> Result<ManagedFile> {
    let (dirs, sections) = match File::parse(data).map_err(|_| invalid("无法解析 PE 文件头"))?
    {
        File::Pe32(pe) => (pe.data_directories(), pe.section_table()),
        File::Pe64(pe) => (pe.data_directories(), pe.section_table()),
        _ => return Err(invalid("需要 PE32 或 PE32+ 文件")),
    };
    let (rva, size) = dirs
        .get(IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR)
        .ok_or_else(|| invalid("此 PE 没有 .NET 运行时目录"))?
        .address_range();
    let mut header = Reader(map(data, &sections, rva, size)?);
    let cb = header.le32()?;
    if !(72..=size).contains(&cb) {
        return Err(invalid(".NET 运行时目录长度无效"));
    }
    header.take(4)?;
    let metadata = map(data, &sections, header.le32()?, header.le32()?)?;
    let (version, heaps) = Heaps::parse(metadata)?;
    Ok(ManagedFile {
        format: ManagedFormat::DotNet,
        version,
        types: heaps.types()?,
    })
}

struct Heaps<'a> {
    tables: Tables<'a>,
    strings: &'a [u8],
    blobs: &'a [u8],
}

struct Definition {
    flags: u32,
    field: usize,
    method: usize,
}

impl<'a> Heaps<'a> {
    fn parse(bytes: &'a [u8]) -> Result<(String, Self)> {
        let mut reader = Reader(bytes);
        if reader.take(4)? != b"BSJB" {
            return Err(invalid(".NET 元数据签名无效"));
        }
        reader.take(8)?;
        let version_len = reader.le32()? as usize;
        if !version_len.is_multiple_of(4) || version_len > 256 {
            return Err(invalid(".NET 元数据版本长度无效"));
        }
        let version = terminated(reader.take(version_len)?, 255)?;
        validate_name(version)?;
        reader.take(2)?;
        let count = reader.le16()?;
        if !(3..=32).contains(&count) {
            return Err(invalid(".NET 元数据流数量无效"));
        }
        let mut streams: Vec<(&str, usize, usize)> = Vec::new();
        for _ in 0..count {
            let start = reader.le32()? as usize;
            let len = reader.le32()? as usize;
            slice(bytes, start, len)?;
            let end = start + len;
            let name = terminated(reader.0, 31)?;
            reader.take((name.len() + 1).next_multiple_of(4))?;
            if !name.starts_with('#')
                || !start.is_multiple_of(4)
                || streams
                    .iter()
                    .any(|&(id, a, b)| name == id || (start < b && a < end))
            {
                return Err(invalid(".NET 元数据流重复、重叠或未对齐"));
            }
            streams.push((name, start, end));
        }
        let header_end = bytes.len() - reader.0.len();
        if streams
            .iter()
            .any(|&(name, start, _)| start < header_end || name == "#-")
        {
            return Err(invalid("只支持目录完整的 .NET 优化元数据表 #~"));
        }
        let stream = |name| {
            streams
                .iter()
                .find(|s| s.0 == name)
                .map(|&(_, start, end)| &bytes[start..end])
                .ok_or_else(|| invalid("缺少 .NET #~、#Strings 或 #Blob 流"))
        };
        let strings = stream("#Strings")?;
        let blobs = stream("#Blob")?;
        if strings.first() != Some(&0) || blobs.first() != Some(&0) {
            return Err(invalid(".NET 堆缺少零号项"));
        }
        let tables = Tables::read(stream("#~")?)?;
        Ok((
            version.to_owned(),
            Self {
                tables,
                strings,
                blobs,
            },
        ))
    }

    fn string(&self, row: &mut Reader<'_>) -> Result<&'a str> {
        let index = row.index(self.tables.string)?;
        let remaining = self
            .strings
            .get(index..)
            .ok_or_else(|| invalid(".NET 名称索引越界"))?;
        terminated(remaining, MAX_NAME)
    }

    fn qualified(&self, row: &mut Reader<'_>, budget: &mut Budget) -> Result<String> {
        let name = self.string(row)?;
        let namespace = self.string(row)?;
        validate_name(name)?;
        if namespace.is_empty() {
            budget.name(name)
        } else {
            budget.name(&format!("{namespace}.{name}"))
        }
    }

    fn signature(&self, row: &mut Reader<'_>) -> Result<&'a [u8]> {
        let index = row.index(self.tables.blob)?;
        let mut input = Reader(
            self.blobs
                .get(index..)
                .ok_or_else(|| invalid(".NET 签名索引越界"))?,
        );
        let length = input.compressed()?;
        if length == 0 || length > MAX_SIGNATURE {
            return Err(invalid(".NET 签名长度无效"));
        }
        input.take(length)
    }

    fn declarations(&self, budget: &mut Budget) -> Result<(Names, Vec<Definition>)> {
        let t = &self.tables;
        let mut refs = t.table(TYPE_REF);
        let mut references = Vec::with_capacity(t.count(TYPE_REF));
        let mut ref_parents = vec![None; t.count(TYPE_REF)];
        for parent in &mut ref_parents {
            let scope = refs.index(t.scope_width())?;
            if scope != 0 {
                let table = [0, 26, 35, TYPE_REF][scope & 3];
                if !(1..=t.count(table)).contains(&(scope >> 2)) {
                    return Err(invalid(".NET 类型引用的范围索引越界"));
                }
                if table == TYPE_REF {
                    *parent = Some((scope >> 2) - 1);
                }
            }
            references.push(self.qualified(&mut refs, budget)?);
        }
        Self::qualify_nested(&mut references, &ref_parents, budget)?;
        let mut defs = t.table(TYPE_DEF);
        let mut definitions = Vec::with_capacity(t.count(TYPE_DEF));
        let mut decls = Vec::with_capacity(t.count(TYPE_DEF));
        let mut fields = List::new(t.count(FIELD));
        let mut methods = List::new(t.count(METHOD));
        for _ in 0..t.count(TYPE_DEF) {
            let flags = defs.le32()?;
            definitions.push(self.qualified(&mut defs, budget)?);
            let base = defs.index(t.type_ref_width())?;
            if base != 0 {
                let table = [TYPE_DEF, TYPE_REF, TYPE_SPEC]
                    .get(base & 3)
                    .ok_or_else(|| invalid(".NET 基类引用标记无效"))?;
                if !(1..=t.count(*table)).contains(&(base >> 2)) {
                    return Err(invalid(".NET 基类索引越界"));
                }
            }
            let field = fields.start(defs.index(t.index(FIELD))?)?;
            let method = methods.start(defs.index(t.index(METHOD))?)?;
            decls.push(Definition {
                flags,
                field,
                method,
            });
        }
        let parents = self.parents()?;
        Self::qualify_nested(&mut definitions, &parents, budget)?;
        Ok((
            Names {
                definitions,
                references,
                specs: t.count(TYPE_SPEC),
            },
            decls,
        ))
    }

    fn parents(&self) -> Result<Vec<Option<usize>>> {
        let t = &self.tables;
        let mut parents = vec![None; t.count(TYPE_DEF)];
        let mut rows = t.table(NESTED);
        let mut id = || -> Result<usize> {
            let index = rows.index(t.index(TYPE_DEF))?;
            if !(1..=t.count(TYPE_DEF)).contains(&index) {
                return Err(invalid(".NET 嵌套类型索引越界"));
            }
            Ok(index - 1)
        };
        for _ in 0..t.count(NESTED) {
            let child = id()?;
            let parent = id()?;
            if parents[child].replace(parent).is_some() {
                return Err(invalid(".NET 嵌套类型有多个父级"));
            }
        }
        Ok(parents)
    }

    fn qualify_nested(
        names: &mut [String],
        parents: &[Option<usize>],
        budget: &mut Budget,
    ) -> Result<()> {
        let mut expanded = Vec::new();
        for (child, &parent) in parents.iter().enumerate() {
            if parent.is_none() {
                continue;
            }
            let mut ancestor = parent;
            let mut parts = vec![names[child].as_str()];
            let mut len = names[child].len();
            while let Some(i) = ancestor {
                len += names[i].len() + 1;
                if parts.len() >= 64 || len > MAX_NAME {
                    return Err(invalid(".NET 嵌套类型循环、过深或名称过长"));
                }
                parts.push(&names[i]);
                ancestor = parents[i];
            }
            if parts.len() > 1 {
                parts.reverse();
                expanded.push((child, budget.name(&parts.join("+"))?));
            }
        }
        for (i, name) in expanded {
            names[i] = name;
        }
        Ok(())
    }

    fn types(&self) -> Result<Vec<ManagedType>> {
        let t = &self.tables;
        let mut budget = Budget::default();
        let (names, decls) = self.declarations(&mut budget)?;
        let mut params = List::new(t.count(PARAM));
        let mut fields = t.table(FIELD);
        let mut methods = t.table(METHOD);
        let mut types = Vec::with_capacity(decls.len());
        for (index, decl) in decls.iter().enumerate() {
            let next = decls.get(index + 1);
            let mut read = |row: &mut Reader<'_>, method| -> Result<ManagedMember> {
                if method {
                    row.take(6)?; // Method body RVA and implementation flags.
                }
                let flags = row.le16()?;
                let name = budget.name(self.string(row)?)?;
                let signature = names.signature(self.signature(row)?, method)?;
                budget.charge(signature.len())?;
                if method {
                    params.start(row.index(t.index(PARAM))?)?;
                }
                Ok(ManagedMember {
                    name,
                    flags,
                    signature,
                })
            };
            let field_end = next.map_or(t.count(FIELD), |d| d.field);
            let method_end = next.map_or(t.count(METHOD), |d| d.method);
            types.push(ManagedType {
                name: names.definitions[index].clone(),
                flags: decl.flags,
                fields: (decl.field..field_end)
                    .map(|_| read(&mut fields, false))
                    .collect::<Result<_>>()?,
                methods: (decl.method..method_end)
                    .map(|_| read(&mut methods, true))
                    .collect::<Result<_>>()?,
            });
        }
        Ok(types)
    }
}

/// One-based first-row indices with a one-past-the-end sentinel.
struct List {
    last: usize,
    count: usize,
}

impl List {
    fn new(count: usize) -> Self {
        Self { last: 0, count }
    }

    fn start(&mut self, index: usize) -> Result<usize> {
        if index == 0
            || index > self.count + 1
            || index < self.last
            || (self.last == 0 && index != 1)
        {
            return Err(invalid(".NET 成员列表索引越界或顺序无效"));
        }
        self.last = index;
        Ok(index - 1)
    }
}

fn terminated(bytes: &[u8], max: usize) -> Result<&str> {
    let end = bytes
        .iter()
        .take(max + 1)
        .position(|b| *b == 0)
        .ok_or_else(|| invalid(".NET 字符串过长或未结束"))?;
    std::str::from_utf8(&bytes[..end]).map_err(|_| invalid(".NET 名称并非有效 UTF-8"))
}
