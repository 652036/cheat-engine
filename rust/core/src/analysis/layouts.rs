use std::{fmt::Write as _, path::Path};

use roxmltree::{Document, Node, ParsingOptions};

use crate::{
    Error, Kind, Result, ValueType, save_bytes,
    table::{MAX_CT_BYTES, escape_xml, read_xml_file},
};

use super::StructureField;

pub const MAX_STRUCTURE_FIELDS: usize = 256;
pub const MAX_STRUCTURE_FIELD_BYTES: usize = 4096;
const MAX_LAYOUTS: usize = 128;
const MAX_TOTAL_FIELDS: usize = 4096;
const MAX_NAME_BYTES: usize = 4096;
const MAX_WARNINGS: usize = 512;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructureLayout {
    pub name: String,
    pub fields: Vec<StructureField>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructureImport {
    pub layouts: Vec<StructureLayout>,
    pub warnings: Vec<String>,
}

impl StructureLayout {
    /// Read reusable fields from modern CSX or the Structures element of a CT.
    pub fn load(path: &Path) -> Result<StructureImport> {
        Self::parse(&read_xml_file(path)?)
    }

    pub fn parse(xml: &str) -> Result<StructureImport> {
        if xml.len() > MAX_CT_BYTES {
            return Err(invalid("结构布局 XML 超出 16 MiB 上限"));
        }
        let options = ParsingOptions {
            allow_dtd: false,
            entity_resolver: None,
            nodes_limit: 500_000,
        };
        let xml = xml.strip_prefix('\u{FEFF}').unwrap_or(xml);
        let document = Document::parse_with_options(xml, options)
            .map_err(|error| Error::Invalid(format!("无法解析结构布局 XML（{error}）")))?;
        let root = document.root_element();
        let structures = if tag(root, "Structures") {
            root
        } else if tag(root, "CheatTable") {
            child(root, "Structures")?.ok_or_else(|| invalid("地址表中没有 Structures 数据"))?
        } else {
            return Err(invalid("结构布局根元素必须是 Structures 或 CheatTable"));
        };
        let mut importer = Importer::default();
        if document.descendants().any(|node| node.is_pi()) {
            importer.warn("已忽略 XML 处理指令".to_owned());
        }
        importer.attributes(structures, &["StructVersion"], "Structures");
        if structures
            .attribute("StructVersion")
            .is_some_and(|version| version != "2")
        {
            importer.warn("结构布局版本与现代格式不同，按第 2 版的显式字段导入".to_owned());
        }
        if tag(root, "CheatTable")
            && root
                .children()
                .any(|node| tag(node, "LuaScript") || tag(node, "AssemblerScript"))
        {
            importer.warn("已跳过地址表脚本".to_owned());
        }
        for (index, node) in structures.children().filter(Node::is_element).enumerate() {
            let context = format!("第 {} 个结构布局", index + 1);
            if !tag(node, "Structure") {
                importer.warn(format!("{context}含有不支持的节点，已跳过"));
                continue;
            }
            if importer.result.layouts.len() >= MAX_LAYOUTS {
                return Err(invalid("结构布局数量超出上限"));
            }
            match importer.layout(node, &context) {
                Ok(layout) => {
                    importer.total_fields += layout.fields.len();
                    if importer.total_fields > MAX_TOTAL_FIELDS {
                        return Err(invalid("结构布局文件的字段总数超出上限"));
                    }
                    importer.result.layouts.push(layout);
                }
                Err(error) => importer.warn(format!("{context}已跳过（{error}）")),
            }
        }
        if importer.omitted > 0 {
            importer
                .result
                .warnings
                .push(format!("另有 {} 条导入提示已折叠", importer.omitted));
        }
        Ok(importer.result)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        save_bytes(path, self.to_xml()?.as_bytes(), overwrite)
    }

    /// Export one layout in CE's standalone CSX format.
    pub fn to_xml(&self) -> Result<String> {
        if self.fields.len() > MAX_STRUCTURE_FIELDS {
            return Err(invalid("结构字段数量超出上限"));
        }
        if self.name.len() > MAX_NAME_BYTES {
            return Err(invalid("结构布局名称超出长度限制"));
        }
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Structures>\n  <Structure Name=\"",
        );
        escape_xml(&mut xml, &self.name, true)?;
        xml.push_str("\" DoNotSaveLocal=\"1\" AutoCreate=\"0\" AutoCreateStructsize=\"4096\" AutoDestroy=\"0\" AutoFill=\"0\" DefaultHex=\"0\" RLECompression=\"0\">\n    <Elements>\n");
        for (index, field) in self.fields.iter().enumerate() {
            let offset = i32::try_from(field.offset).map_err(|_| {
                Error::Invalid(format!(
                    "第 {} 个字段的偏移超出 CSX 有符号 32 位范围",
                    index + 1
                ))
            })?;
            if field.name.len() > MAX_NAME_BYTES
                || field.value_type.width() > MAX_STRUCTURE_FIELD_BYTES
            {
                return Err(Error::Invalid(format!(
                    "第 {} 个字段的名称或宽度超出限制",
                    index + 1
                )));
            }
            let (kind, signed) = match field.value_type.kind() {
                Kind::U8 => ("Byte", false),
                Kind::I8 => ("Byte", true),
                Kind::U16 => ("2 Bytes", false),
                Kind::I16 => ("2 Bytes", true),
                Kind::U32 => ("4 Bytes", false),
                Kind::I32 => ("4 Bytes", true),
                Kind::U64 => ("8 Bytes", false),
                Kind::I64 => ("8 Bytes", true),
                Kind::F32 => ("Float", false),
                Kind::F64 => ("Double", false),
                Kind::Bytes => ("Array of byte", false),
                Kind::Utf8 => ("String", false),
                Kind::Utf16 => ("Unicode String", false),
                Kind::Bits | Kind::Group => {
                    return Err(Error::Invalid(format!(
                        "第 {} 个字段的类型无法用 CSX 表示",
                        index + 1
                    )));
                }
            };
            // CE has one display selector, so signed integer plus hex cannot be represented together.
            if field.show_hex && signed {
                return Err(Error::Invalid(format!(
                    "第 {} 个字段同时使用有符号整数和十六进制，CSX 只支持一种显示方式",
                    index + 1
                )));
            }
            let display = match (field.show_hex, signed || field.value_type.kind().is_float()) {
                (true, _) => "hexadecimal",
                (_, true) => "signed integer",
                _ => "unsigned integer",
            };
            write!(xml, "      <Element Offset=\"{offset}\" OffsetHex=\"{:08X}\" Vartype=\"{kind}\" Bytesize=\"{}\" DisplayMethod=\"{display}\" Description=\"", offset.cast_unsigned(), field.value_type.width()).unwrap();
            escape_xml(&mut xml, &field.name, true)?;
            xml.push_str("\"/>\n");
        }
        xml.push_str("    </Elements>\n  </Structure>\n</Structures>\n");
        Ok(xml)
    }
}

#[derive(Default)]
struct Importer {
    result: StructureImport,
    omitted: usize,
    total_fields: usize,
}

impl Importer {
    fn warn(&mut self, warning: String) {
        if self.result.warnings.len() < MAX_WARNINGS {
            self.result.warnings.push(warning);
        } else {
            self.omitted += 1;
        }
    }

    fn attributes(&mut self, node: Node<'_, '_>, known: &[&str], context: &str) {
        for attr in node.attributes() {
            if attr.namespace().is_some() || !known.contains(&attr.name()) {
                self.warn(format!(
                    "{context}已忽略属性 {}",
                    truncate_name(attr.name())
                ));
            }
        }
    }

    fn layout(&mut self, node: Node<'_, '_>, context: &str) -> Result<StructureLayout> {
        let name = node.attribute("Name").unwrap_or_default();
        if name.len() > MAX_NAME_BYTES {
            return Err(invalid("结构布局名称超出长度限制"));
        }
        self.attributes(
            node,
            &[
                "Name",
                "DefaultHex",
                "DoNotSaveLocal",
                "AutoCreate",
                "AutoCreateStructsize",
                "AutoDestroy",
                "AutoFill",
                "RLECompression",
            ],
            context,
        );
        let settings = ["DefaultHex", "AutoCreate", "AutoDestroy", "AutoFill"];
        if settings
            .iter()
            .any(|&name| node.attribute(name) == Some("1"))
        {
            self.warn(format!(
                "{context}已忽略默认显示或自动生成设置，保留显式的字段布局"
            ));
        }
        for item in node.children().filter(Node::is_element) {
            if !tag(item, "Elements") {
                self.warn(format!("{context}已忽略结构字段区以外的节点"));
            }
        }
        let mut fields = Vec::new();
        if let Some(elements) = child(node, "Elements")? {
            self.attributes(elements, &[], context);
            for (index, element) in elements.children().filter(Node::is_element).enumerate() {
                let context = format!("{context}的第 {} 个字段", index + 1);
                if !tag(element, "Element") {
                    self.warn(format!("{context}的标签不受支持，已跳过"));
                    continue;
                }
                if let Err(error) = self.field(element, &context, &mut fields) {
                    self.warn(format!("{context}已跳过（{error}）"));
                }
            }
        }
        Ok(StructureLayout {
            name: name.to_owned(),
            fields,
        })
    }

    fn field(
        &mut self,
        node: Node<'_, '_>,
        context: &str,
        fields: &mut Vec<StructureField>,
    ) -> Result<()> {
        let offset: i32 = read_integer(node, "Offset")?;
        let bytes: usize = read_integer(node, "Bytesize")?;
        if !(1..=MAX_STRUCTURE_FIELD_BYTES).contains(&bytes) {
            return Err(invalid("Bytesize 超出 1 至 4096 的范围"));
        }
        let count: usize = node
            .attribute("RLECount")
            .map(|value| value.parse().map_err(|_| invalid("RLECount 必须为正整数")))
            .transpose()?
            .unwrap_or(1);
        if count == 0 || count > MAX_STRUCTURE_FIELDS - fields.len() {
            return Err(invalid("字段数或 RLECount 超出布局上限"));
        }
        let name = node.attribute("Description").unwrap_or_default();
        if name.len() > MAX_NAME_BYTES {
            return Err(invalid("字段名称超出长度限制"));
        }
        let method = node
            .attribute("DisplayMethod")
            .unwrap_or("unsigned integer")
            .to_ascii_lowercase();
        let (signed, show_hex) = match method.as_str() {
            "unsigned integer" => (false, false),
            "signed integer" => (true, false),
            "hexadecimal" => (false, true),
            _ => return Err(invalid("未知的 DisplayMethod")),
        };
        let ty = node
            .attribute("Vartype")
            .ok_or_else(|| invalid("缺少 Vartype"))?;
        let mut pointer_value = false;
        let (kind, units) = match ty.to_ascii_lowercase().as_str() {
            "byte" => (if signed { Kind::I8 } else { Kind::U8 }, 1),
            "2 bytes" => (if signed { Kind::I16 } else { Kind::U16 }, 1),
            "4 bytes" => (if signed { Kind::I32 } else { Kind::U32 }, 1),
            "8 bytes" => (if signed { Kind::I64 } else { Kind::U64 }, 1),
            "float" => (Kind::F32, 1),
            "double" => (Kind::F64, 1),
            "array of byte" => (Kind::Bytes, bytes),
            "string" => (Kind::Utf8, bytes),
            "unicode string" if bytes.is_multiple_of(2) => (Kind::Utf16, bytes / 2),
            "unicode string" => return Err(invalid("UTF-16 字段的 Bytesize 必须为偶数")),
            "pointer" if node.attribute("Nested") == Some("1") => {
                return Err(invalid("嵌套结构需要独立定义"));
            }
            "pointer" => {
                pointer_value = true;
                match bytes {
                    4 => (Kind::U32, 1),
                    8 => (Kind::U64, 1),
                    _ => return Err(invalid("指针字段必须为 4 或 8 字节")),
                }
            }
            _ => return Err(invalid("不支持该 Vartype")),
        };
        let value_type = ValueType::new(kind, units)?;
        if value_type.width() != bytes {
            return Err(invalid("Bytesize 与字段类型标称宽度不一致"));
        }
        let offset = i64::from(offset);
        if i32::try_from(offset + (bytes * (count - 1)) as i64).is_err() {
            return Err(invalid("RLECount 展开后的字段偏移超出有符号 32 位范围"));
        }
        self.attributes(
            node,
            &[
                "Offset",
                "OffsetHex",
                "Description",
                "Vartype",
                "Bytesize",
                "DisplayMethod",
                "RLECount",
            ],
            context,
        );
        if pointer_value {
            self.warn(format!("{context}的指针仅按数值读取，已忽略其引用行为"));
        }
        if signed && !kind.is_numeric() {
            self.warn(format!(
                "{context}的有符号整数显示方式不适用于此类型，已忽略"
            ));
        }
        if node.children().any(|node| node.is_element()) {
            self.warn(format!("{context}已忽略嵌套字段内容"));
        }
        fields.extend((0..count).map(|index| StructureField {
            name: name.to_owned(),
            offset: offset + (index * bytes) as i64,
            value_type,
            show_hex: show_hex || pointer_value,
        }));
        Ok(())
    }
}

fn tag(node: Node<'_, '_>, name: &str) -> bool {
    node.tag_name().namespace().is_none() && node.has_tag_name(name)
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Result<Option<Node<'a, 'input>>> {
    let mut children = node.children().filter(|&node| tag(node, name));
    let result = children.next();
    if children.next().is_some() {
        return Err(Error::Invalid(format!("存在重复的 {name} 字段")));
    }
    Ok(result)
}

fn read_integer<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Result<T> {
    node.attribute(name)
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| Error::Invalid(format!("{name} 缺失或不是支持的整数")))
}

fn truncate_name(name: &str) -> &str {
    let end = name
        .char_indices()
        .nth(128)
        .map_or(name.len(), |(index, _)| index);
    &name[..end]
}

fn invalid(text: &str) -> Error {
    Error::Invalid(text.to_owned())
}
