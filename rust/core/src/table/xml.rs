use std::{collections::BTreeSet, io::Read as _, path::Path};

use roxmltree::{Document, Node, ParsingOptions};

use crate::{Error, Kind, Result, ValueType, memory::open_regular, parse_address};

use super::{
    Address, AddressBase, CT_VERSION, MAX_CT_BYTES, MAX_POINTER_OFFSETS, MAX_TABLE_CELL_BYTES,
    MAX_TABLE_DEPTH, MAX_TABLE_ENTRIES, Table, TableEntry, TableImport, parse_address_offset,
};

const MAX_XML_NODES: u32 = 500_000;
const MAX_DESCRIPTION_BYTES: usize = 64 * 1024;
const MAX_WARNINGS: usize = 1_000;
const MAX_WARNING_BYTES: usize = 1024;
const MAX_CT_ID: u64 = i32::MAX as u64;
const ENTRY_FIELDS: &[&str] = &[
    "ID",
    "Description",
    "GroupHeader",
    "ShowAsHex",
    "ShowAsSigned",
    "VariableType",
    "Length",
    "Unicode",
    "CodePage",
    "ZeroTerminate",
    "ByteLength",
    "BitStart",
    "BitLength",
    "ShowAsBinary",
    "Address",
    "Offsets",
    "CheatEntries",
];

pub(super) fn load(path: &Path) -> Result<TableImport> {
    parse(&read_xml_file(path)?)
}

pub(crate) fn read_xml_file(path: &Path) -> Result<String> {
    let file = open_regular(path)?;
    let size = file.metadata()?.len();
    if size > MAX_CT_BYTES as u64 {
        return Err(invalid("XML 文件超出 16 MiB 上限"));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size as usize)
        .map_err(|error| Error::Invalid(format!("无法为 XML 文件分配内存（{error}）")))?;
    file.take((MAX_CT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CT_BYTES {
        return Err(invalid("XML 文件超出 16 MiB 上限"));
    }
    if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(bytes, u16::from_le_bytes)
    } else if let Some(bytes) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(bytes, u16::from_be_bytes)
    } else if bytes.starts_with(b"<\0") {
        decode_utf16(&bytes, u16::from_le_bytes)
    } else if bytes.starts_with(b"\0<") {
        decode_utf16(&bytes, u16::from_be_bytes)
    } else {
        String::from_utf8(bytes).map_err(|_| invalid("XML 文件必须采用 UTF-8 或 UTF-16 编码"))
    }
}

fn decode_utf16(bytes: &[u8], read_unit: fn([u8; 2]) -> u16) -> Result<String> {
    let (units, remaining) = bytes.as_chunks::<2>();
    if !remaining.is_empty() {
        return Err(invalid("UTF-16 文件含有不完整的编码单元"));
    }
    let mut text = String::with_capacity(bytes.len() / 2);
    for character in char::decode_utf16(units.iter().copied().map(read_unit)) {
        text.push(character.map_err(|_| invalid("XML 文件含有无效的 UTF-16 字符"))?);
        if text.len() > MAX_CT_BYTES {
            return Err(invalid("解码后的 XML 文件超出 16 MiB 上限"));
        }
    }
    Ok(text)
}

pub(super) fn parse(text: &str) -> Result<TableImport> {
    if text.len() > MAX_CT_BYTES {
        return Err(invalid("地址表超出 16 MiB 上限"));
    }
    let options = ParsingOptions {
        allow_dtd: false,
        entity_resolver: None,
        nodes_limit: MAX_XML_NODES,
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let document = Document::parse_with_options(text, options)
        .map_err(|error| Error::Invalid(format!("无法解析地址表 XML（{error}）")))?;
    let root = document.root_element();
    if !is_tag(root, "CheatTable") {
        return Err(invalid("地址表根元素必须是 CheatTable"));
    }

    if root.children().any(has_text) {
        return Err(invalid("CheatTable 中包含未放入字段的文本"));
    }
    let mut parser = EntryParser::new();
    let mut count = 0;
    let mut instruction_count = 0;
    for node in document.descendants() {
        if node.is_pi() {
            instruction_count += 1;
        }
        if is_tag(node, "CheatEntry") {
            count += 1;
            if count > MAX_TABLE_ENTRIES {
                return Err(invalid("地址表条目数超出上限"));
            }
            if let Ok(Some(id)) = field_text(node, "ID").map(|id| id.and_then(parse_id)) {
                parser.reserved.insert(id);
            }
        }
    }
    if instruction_count > 0 {
        parser.warn(format!("忽略 {instruction_count} 条 XML 处理指令"));
    }
    match root.attribute("CheatEngineTableVersion") {
        Some(version) => match version.parse::<u32>() {
            Ok(version) if version == CT_VERSION => {}
            Ok(version) => parser.warn(format!(
                "地址表版本为 {version}，按版本 {CT_VERSION} 的数据字段导入"
            )),
            Err(_) => parser.warn("地址表版本无效，按版本 45 的数据字段导入".to_owned()),
        },
        None => parser.warn("地址表未声明版本，按版本 45 的数据字段导入".to_owned()),
    }
    parser.warn_attributes(root, &["CheatEngineTableVersion"], "地址表");
    for child in root.children().filter(Node::is_element) {
        if is_tag(child, "CheatEntries") {
            continue;
        }
        if is_tag(child, "UserdefinedSymbols") && !has_content(child) {
            continue;
        }
        let tag = child.tag_name().name();
        if matches!(tag, "LuaScript" | "LuaScriptEntry" | "AssemblerScript") {
            parser.warn(format!("已跳过地址表脚本 {tag}"));
        } else {
            parser.warn(format!("忽略地址表字段 {tag}"));
        }
    }
    let entries = match field(root, "CheatEntries")? {
        Some(node) => parser.entries(node, 1)?,
        None => Vec::new(),
    };
    if parser.suppressed > 0 {
        parser
            .warnings
            .push(format!("另有 {} 条导入提示已折叠", parser.suppressed));
    }
    Ok(TableImport {
        table: Table { entries },
        warnings: parser.warnings,
    })
}

struct EntryParser {
    reserved: BTreeSet<u64>,
    assigned: BTreeSet<u64>,
    next_id: u64,
    line_position: usize,
    line_number: usize,
    warnings: Vec<String>,
    suppressed: usize,
}

impl EntryParser {
    fn new() -> Self {
        Self {
            reserved: BTreeSet::new(),
            assigned: BTreeSet::new(),
            next_id: 0,
            line_position: 0,
            line_number: 1,
            warnings: Vec::new(),
            suppressed: 0,
        }
    }

    fn warn(&mut self, mut warning: String) {
        if self.warnings.len() < MAX_WARNINGS {
            if warning.len() > MAX_WARNING_BYTES {
                let mut boundary = MAX_WARNING_BYTES;
                while !warning.is_char_boundary(boundary) {
                    boundary -= 1;
                }
                warning.truncate(boundary);
                warning.push('…');
            }
            self.warnings.push(warning);
        } else {
            self.suppressed += 1;
        }
    }

    fn warn_attributes(&mut self, node: Node<'_, '_>, known: &[&str], context: &str) {
        for attribute in node.attributes() {
            if attribute.namespace().is_some() || !known.contains(&attribute.name()) {
                self.warn(format!("{context}忽略属性 {}", attribute.name()));
            }
        }
    }

    fn entries(&mut self, container: Node<'_, '_>, depth: usize) -> Result<Vec<TableEntry>> {
        self.warn_attributes(container, &[], "CheatEntries");
        let mut entries = Vec::new();
        for child in container.children() {
            if has_text(child) {
                self.warn("忽略 CheatEntries 中的非条目文本".to_owned());
            }
            if !child.is_element() {
                continue;
            }
            if !is_tag(child, "CheatEntry") {
                self.warn(format!(
                    "忽略 CheatEntries 中的元素 {}",
                    child.tag_name().name()
                ));
                continue;
            }
            if depth > MAX_TABLE_DEPTH {
                return Err(invalid("地址表分组嵌套过深"));
            }
            let position = child.range().start;
            let between = &child.document().input_text().as_bytes()[self.line_position..position];
            self.line_number += between.iter().filter(|&&byte| byte == b'\n').count();
            self.line_position = position;
            let line = self.line_number;
            match self.record(child, line) {
                Ok(mut entry) => {
                    if let Some(children) = field(child, "CheatEntries")? {
                        entry.children = self.entries(children, depth + 1)?;
                    }
                    entries.push(entry);
                }
                Err(error) => {
                    let children = child
                        .descendants()
                        .skip(1)
                        .filter(|&node| is_tag(node, "CheatEntry"))
                        .count();
                    let suffix = if children == 0 {
                        String::new()
                    } else {
                        format!("，同时跳过 {children} 个子条目")
                    };
                    self.warn(format!("第 {line} 行：跳过条目（{error}）{suffix}"));
                }
            }
        }
        Ok(entries)
    }

    fn record(&mut self, node: Node<'_, '_>, line: usize) -> Result<TableEntry> {
        let context = format!("第 {line} 行条目");
        let variable_type = field_text(node, "VariableType")?.map(str::trim);
        if variable_type.is_some_and(|ty| ty.eq_ignore_ascii_case("Auto Assembler Script"))
            || node.children().filter(Node::is_element).any(|child| {
                matches!(
                    child.tag_name().name(),
                    "AssemblerScript" | "LuaScript" | "LuaScriptEntry"
                )
            })
        {
            return Err(invalid("脚本条目不会导入"));
        }
        // Validate the optional child container here so a single malformed record
        // does not hide its siblings.
        field(node, "CheatEntries")?;
        let description = field_text(node, "Description")?.unwrap_or_default();
        let description = description
            .trim()
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap_or(description);
        if description.len() > MAX_DESCRIPTION_BYTES {
            return Err(invalid("描述文字超出长度限制"));
        }
        let group = flag(node, "GroupHeader")?.unwrap_or(false);
        let show_hex = flag(node, "ShowAsHex")?.unwrap_or(false);
        let show_binary = flag(node, "ShowAsBinary")?.unwrap_or(false);
        let signed = flag(node, "ShowAsSigned")?.unwrap_or(false);
        let mut address = field_text(node, "Address")?
            .map(|text| {
                let mut address = Address::parse(text)?;
                if text != "0" && address.base == AddressBase::ZeroPlaceholder {
                    address.base = AddressBase::Absolute(0);
                }
                Ok::<_, Error>(address)
            })
            .transpose()?;
        if let Some(offsets) = field(node, "Offsets")? {
            let address = address
                .as_mut()
                .ok_or_else(|| invalid("指针链缺少基础地址"))?;
            address.offsets = self.offsets(offsets, &context)?;
        }
        let value_type = if group {
            if variable_type.is_some() {
                self.warn(format!("{context}是分组，已忽略其 VariableType"));
            }
            None
        } else {
            if address.is_none() {
                return Err(invalid("数值条目缺少 Address"));
            }
            let variable_type =
                variable_type.ok_or_else(|| invalid("数值条目缺少 VariableType"))?;
            Some(self.value_type(node, variable_type, signed, &context)?)
        };
        if node.children().any(has_text) {
            self.warn(format!("{context}含有未放入字段的文本，已忽略"));
        }
        self.warn_attributes(node, &[], &context);
        for child in node.children().filter(Node::is_element) {
            let tag = child.tag_name().name();
            if child.tag_name().namespace().is_some() || !ENTRY_FIELDS.contains(&tag) {
                let field = if tag == "LastState" {
                    "LastState（保存值和激活状态）"
                } else {
                    tag
                };
                self.warn(format!("{context}忽略字段 {field}"));
            } else if !matches!(tag, "Offsets" | "CheatEntries") {
                self.warn_attributes(child, &[], &format!("{context}的 {tag} "));
            }
        }
        let id = self.id(field_text(node, "ID")?, &context);
        Ok(TableEntry {
            id,
            description: description.to_owned(),
            address,
            value_type,
            show_hex,
            show_binary,
            children: Vec::new(),
        })
    }

    fn id(&mut self, text: Option<&str>, context: &str) -> u64 {
        if let Some(id) = text.and_then(parse_id)
            && self.assigned.insert(id)
        {
            return id;
        }
        while self.reserved.contains(&self.next_id) || self.assigned.contains(&self.next_id) {
            self.next_id += 1;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.assigned.insert(id);
        self.warn(format!("{context}的编号缺失、无效或重复，已分配编号 {id}"));
        id
    }

    fn offsets(&mut self, node: Node<'_, '_>, context: &str) -> Result<Vec<i64>> {
        self.warn_attributes(node, &[], &format!("{context}的 Offsets "));
        let mut offsets = Vec::new();
        for child in node.children() {
            if has_text(child) {
                return Err(invalid("Offsets 包含无法解析的文本"));
            }
            if !child.is_element() {
                continue;
            }
            if !is_tag(child, "Offset") {
                return Err(invalid("Offsets 包含无法解析的步骤"));
            }
            if offsets.len() >= MAX_POINTER_OFFSETS {
                return Err(invalid("指针链超出长度限制"));
            }
            self.warn_attributes(child, &[], &format!("{context}的 Offset "));
            let text = scalar_text(child)?.trim();
            let offset = if text.starts_with(['+', '-']) {
                i32::try_from(parse_address_offset(text)?)
                    .map_err(|_| invalid("指针偏移超出有符号 32 位范围"))?
            } else {
                // Cheat Engine stores a pointer offset in a signed 32-bit integer.
                let raw = u32::try_from(parse_address(text)?)
                    .map_err(|_| invalid("指针偏移超出 32 位范围"))?;
                raw.cast_signed()
            };
            offsets.push(i64::from(offset));
        }
        offsets.reverse();
        Ok(offsets)
    }

    fn value_type(
        &mut self,
        node: Node<'_, '_>,
        name: &str,
        signed: bool,
        context: &str,
    ) -> Result<ValueType> {
        let ty = match name.to_ascii_lowercase().as_str() {
            "byte" => ValueType::new(if signed { Kind::I8 } else { Kind::U8 }, 1),
            "2 bytes" => ValueType::new(if signed { Kind::I16 } else { Kind::U16 }, 1),
            "4 bytes" => ValueType::new(if signed { Kind::I32 } else { Kind::U32 }, 1),
            "8 bytes" => ValueType::new(if signed { Kind::I64 } else { Kind::U64 }, 1),
            "float" => ValueType::new(Kind::F32, 1),
            "double" => ValueType::new(Kind::F64, 1),
            "array of byte" => ValueType::new(Kind::Bytes, integer(node, "ByteLength")?),
            "binary" => ValueType::bits(
                u8::try_from(integer(node, "BitStart")?)
                    .map_err(|_| invalid("BitStart 超出范围"))?,
                integer(node, "BitLength")?,
            ),
            "string" | "unicode string" => {
                let unicode =
                    flag(node, "Unicode")?.unwrap_or(name.eq_ignore_ascii_case("Unicode String"));
                if flag(node, "CodePage")?.unwrap_or(false) && !unicode {
                    return Err(invalid("系统代码页字符串不在支持范围内"));
                }
                if flag(node, "ZeroTerminate")? == Some(false) {
                    self.warn(format!(
                        "{context}忽略 ZeroTerminate=0，字符串按固定宽度及首个零值终止读取"
                    ));
                }
                let kind = if unicode { Kind::Utf16 } else { Kind::Utf8 };
                ValueType::new(kind, integer(node, "Length")?)
            }
            _ => return Err(invalid("不支持该 VariableType")),
        }?;
        if ty.width() > MAX_TABLE_CELL_BYTES {
            return Err(invalid("单个地址表数值超出 64 KiB 上限"));
        }
        Ok(ty)
    }
}

fn parse_id(text: &str) -> Option<u64> {
    text.trim().parse().ok().filter(|&id| id <= MAX_CT_ID)
}

fn is_tag(node: Node<'_, '_>, name: &str) -> bool {
    node.tag_name().namespace().is_none() && node.has_tag_name(name)
}

fn has_text(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|text| !text.trim().is_empty())
}

fn has_content(node: Node<'_, '_>) -> bool {
    node.attributes().len() != 0
        || node.children().any(|child| {
            child.is_element() || child.text().is_some_and(|text| !text.trim().is_empty())
        })
}

fn field<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Option<Node<'a, 'input>>> {
    let mut fields = node.children().filter(|&child| is_tag(child, name));
    let result = fields.next();
    if fields.next().is_some() {
        return Err(Error::Invalid(format!("存在重复的 {name} 字段")));
    }
    Ok(result)
}

fn field_text<'a>(node: Node<'a, '_>, name: &str) -> Result<Option<&'a str>> {
    field(node, name)?.map(scalar_text).transpose()
}

fn scalar_text<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    let mut text = node.children().filter(|child| child.is_text());
    let first = text
        .next()
        .and_then(|child| child.text())
        .unwrap_or_default();
    if node
        .children()
        .any(|child| child.is_element() || child.is_pi())
        || text.next().is_some()
    {
        return Err(Error::Invalid(format!(
            "{} 含有不支持的嵌套标记",
            node.tag_name().name()
        )));
    }
    Ok(first)
}

fn flag(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    field_text(node, name)?
        .map(|text| match text.trim() {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(Error::Invalid(format!("{name} 只能是 0 或 1"))),
        })
        .transpose()
}

fn integer(node: Node<'_, '_>, name: &str) -> Result<usize> {
    field_text(node, name)?
        .and_then(|text| text.trim().parse::<usize>().ok())
        .ok_or_else(|| Error::Invalid(format!("{name} 缺失或不为非负整数")))
}

fn invalid(text: &str) -> Error {
    Error::Invalid(text.to_owned())
}

pub(super) fn write(table: &Table) -> Result<String> {
    let mut writer = XmlWriter {
        text: format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<CheatTable CheatEngineTableVersion=\"{CT_VERSION}\">\n"
        ),
        nodes: 3,
        ids: BTreeSet::new(),
    };
    writer.entries(&table.entries, 1, 1)?;
    writer.close(0, "CheatTable");
    writer.check_limits()?;
    Ok(writer.text)
}

struct XmlWriter {
    text: String,
    nodes: u32,
    ids: BTreeSet<u64>,
}

impl XmlWriter {
    fn entries(&mut self, entries: &[TableEntry], depth: usize, indent: usize) -> Result<()> {
        if depth > MAX_TABLE_DEPTH {
            return Err(invalid("地址表分组嵌套过深"));
        }
        self.open(indent, "CheatEntries");
        for entry in entries {
            let indent = indent + 1;
            self.record(entry, indent)?;
            if !entry.children.is_empty() {
                self.entries(&entry.children, depth + 1, indent + 1)?;
            }
            self.close(indent, "CheatEntry");
            self.check_limits()?;
        }
        self.close(indent, "CheatEntries");
        Ok(())
    }

    fn record(&mut self, entry: &TableEntry, indent: usize) -> Result<()> {
        if self.ids.len() >= MAX_TABLE_ENTRIES {
            return Err(invalid("地址表条目数超出上限"));
        }
        if entry.id > MAX_CT_ID || !self.ids.insert(entry.id) {
            return Err(Error::Invalid(format!(
                "条目编号 {} 超出范围或重复",
                entry.id
            )));
        }
        if entry.description.len() > MAX_DESCRIPTION_BYTES {
            return Err(invalid("描述文字超出长度限制"));
        }
        self.open(indent, "CheatEntry");
        let indent = indent + 1;
        self.field(indent, "ID", &entry.id.to_string())?;
        self.field(indent, "Description", &format!("\"{}\"", entry.description))?;
        if entry.show_hex {
            self.field(indent, "ShowAsHex", "1")?;
        }
        if let Some(ty) = entry.value_type {
            if entry.address.is_none() {
                return Err(Error::Invalid(format!("条目 {} 缺少地址", entry.id)));
            }
            if ty.width() > MAX_TABLE_CELL_BYTES {
                return Err(invalid("单个地址表数值超出 64 KiB 上限"));
            }
            self.value_type(ty, indent)?;
            if ty.kind() == Kind::Bits || entry.show_binary {
                self.field(indent, "ShowAsBinary", bool_text(entry.show_binary))?;
            }
        } else {
            self.field(indent, "GroupHeader", "1")?;
            if entry.show_binary {
                self.field(indent, "ShowAsBinary", "1")?;
            }
        }
        if let Some(address) = &entry.address {
            self.address(address, indent)?;
        }
        self.check_limits()
    }

    fn value_type(&mut self, ty: ValueType, indent: usize) -> Result<()> {
        let kind = ty.kind();
        let name = match kind {
            Kind::U8 | Kind::I8 => "Byte",
            Kind::U16 | Kind::I16 => "2 Bytes",
            Kind::U32 | Kind::I32 => "4 Bytes",
            Kind::U64 | Kind::I64 => "8 Bytes",
            Kind::F32 => "Float",
            Kind::F64 => "Double",
            Kind::Utf8 | Kind::Utf16 => "String",
            Kind::Bytes => "Array of byte",
            Kind::Bits => "Binary",
            Kind::Group => return Err(invalid("分组条目应使用空数值类型")),
        };
        self.field(indent, "VariableType", name)?;
        if kind.is_int() {
            let signed = matches!(kind, Kind::I8 | Kind::I16 | Kind::I32 | Kind::I64);
            self.field(indent, "ShowAsSigned", bool_text(signed))?;
        }
        match kind {
            Kind::Utf8 | Kind::Utf16 => {
                self.field(indent, "Length", &ty.len().to_string())?;
                self.field(indent, "Unicode", bool_text(kind == Kind::Utf16))?;
                self.field(indent, "CodePage", "0")?;
                self.field(indent, "ZeroTerminate", "1")?;
            }
            Kind::Bytes => self.field(indent, "ByteLength", &ty.len().to_string())?,
            Kind::Bits => {
                self.field(indent, "BitStart", &ty.bit_start().to_string())?;
                self.field(indent, "BitLength", &ty.len().to_string())?;
            }
            _ => {}
        }
        Ok(())
    }

    fn address(&mut self, address: &Address, indent: usize) -> Result<()> {
        if address.offsets.len() > MAX_POINTER_OFFSETS {
            return Err(invalid("指针链超出长度限制"));
        }
        let base = address.base_expression();
        if Address::parse(&base)?.base != address.base {
            return Err(invalid("无法在地址表格式中表示该地址"));
        }
        self.field(indent, "Address", &base)?;
        if !address.offsets.is_empty() {
            self.open(indent, "Offsets");
            for &offset in address.offsets.iter().rev() {
                let offset = i32::try_from(offset)
                    .map_err(|_| invalid("指针偏移超出地址表格式的有符号 32 位范围"))?;
                let sign = if offset < 0 { "-" } else { "" };
                self.field(
                    indent + 1,
                    "Offset",
                    &format!("{sign}{:X}", offset.unsigned_abs()),
                )?;
            }
            self.close(indent, "Offsets");
        }
        Ok(())
    }

    fn field(&mut self, indent: usize, name: &str, value: &str) -> Result<()> {
        self.indent(indent);
        self.text.push('<');
        self.text.push_str(name);
        self.text.push('>');
        escape_xml(&mut self.text, value, false)?;
        self.text.push_str("</");
        self.text.push_str(name);
        self.text.push_str(">\n");
        self.nodes += 3;
        Ok(())
    }

    fn open(&mut self, indent: usize, name: &str) {
        self.indent(indent);
        self.text.push('<');
        self.text.push_str(name);
        self.text.push_str(">\n");
        self.nodes += 2;
    }

    fn close(&mut self, indent: usize, name: &str) {
        self.indent(indent);
        self.text.push_str("</");
        self.text.push_str(name);
        self.text.push_str(">\n");
        self.nodes += 1;
    }

    fn indent(&mut self, indent: usize) {
        self.text.extend(std::iter::repeat_n(' ', indent * 2));
    }

    fn check_limits(&self) -> Result<()> {
        if self.text.len() > MAX_CT_BYTES || self.nodes > MAX_XML_NODES {
            return Err(invalid("地址表 XML 大小或节点数超出上限"));
        }
        Ok(())
    }
}

fn bool_text(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

/// Append XML 1.0 character data or a double-quoted attribute's value.
pub(crate) fn escape_xml(output: &mut String, value: &str, attribute: bool) -> Result<()> {
    for character in value.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&apos;"),
            '\r' => output.push_str("&#xD;"),
            '\n' if attribute => output.push_str("&#xA;"),
            '\t' if attribute => output.push_str("&#x9;"),
            '\t'
            | '\n'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => output.push(character),
            _ => return Err(invalid("文本含有 XML 1.0 无法表示的字符")),
        }
    }
    Ok(())
}
