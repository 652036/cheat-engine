mod export;
mod reference;

use std::path::{Path, PathBuf};

use roxmltree::{Document, Node, ParsingOptions};

use crate::{
    Error, Kind, Result, ValueType,
    table::{MAX_CT_BYTES, ignored_xml_markup, read_xml_file},
};

use super::{MAX_STRUCTURE_DEPTH, StructureField, StructureReference, StructureTarget};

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
    /// Canonical path of a partial file import, retained when warnings are
    /// dismissed. This includes every CT imported as a CSX layout set.
    pub protected_source: Option<PathBuf>,
}

impl StructureLayout {
    /// Read reusable fields from modern CSX or the Structures element of a CT.
    pub fn load(path: &Path) -> Result<StructureImport> {
        let mut import = Self::parse(&read_xml_file(path)?)?;
        if !import.warnings.is_empty() {
            import.protected_source = Some(path.canonicalize()?);
        }
        Ok(import)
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
        if let Some(warning) = ignored_xml_markup(&document) {
            importer.warn(warning.to_owned());
        }
        if tag(root, "CheatTable") {
            importer.warn("只导入 CT 中的结构布局，CSX 不含地址记录和其他表格数据".to_owned());
        }
        if tag(root, "CheatTable")
            && root
                .children()
                .any(|node| tag(node, "LuaScript") || tag(node, "AssemblerScript"))
        {
            importer.warn("已跳过地址表脚本".to_owned());
        }
        Self::import_layouts(structures, importer)
    }

    /// The CT parser has already checked document-wide comments and PIs.
    pub(crate) fn parse_embedded(structures: Node<'_, '_>) -> Result<StructureImport> {
        Self::import_layouts(structures, Importer::default())
    }

    fn import_layouts(structures: Node<'_, '_>, mut importer: Importer) -> Result<StructureImport> {
        importer.attributes(structures, &["StructVersion"], "Structures");
        if structures
            .attribute("StructVersion")
            .is_some_and(|version| version != "2")
        {
            importer.warn("结构布局版本与现代格式不同，按第 2 版的显式字段导入".to_owned());
        }
        // CSX stores field data in attributes, not in character data.
        if structures
            .descendants()
            .any(|node| node.is_text() && node.text().is_some_and(|text| !text.trim().is_empty()))
        {
            importer.warn("已忽略结构布局中的文本".to_owned());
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
            match importer.layout(node, &context, 0) {
                Ok(layout) => {
                    if importer.total_fields > MAX_TOTAL_FIELDS {
                        return Err(invalid("结构布局文件的字段总数超出上限"));
                    }
                    importer.result.layouts.push(layout);
                }
                Err(error) => importer.warn(format!("{context}已跳过（{error}）")),
            }
        }
        importer.check_targets();
        if importer.omitted > 0 {
            importer
                .result
                .warnings
                .push(format!("另有 {} 条导入提示已折叠", importer.omitted));
        }
        Ok(importer.result)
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

    fn layout(
        &mut self,
        node: Node<'_, '_>,
        context: &str,
        depth: usize,
    ) -> Result<StructureLayout> {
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
                if let Err(error) = self.field(element, &context, &mut fields, depth) {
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
        depth: usize,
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
        let pointer = ty.eq_ignore_ascii_case("pointer");
        let nested = pointer && node.attribute("Nested") == Some("1");
        let custom = ty.eq_ignore_ascii_case("custom");
        if !custom && (node.has_attribute("Customtype") || node.has_attribute("RustNumericFormat"))
        {
            return Err(invalid("自定义格式要求 Vartype 为 Custom"));
        }
        let mut custom_name = None;
        let (kind, units) = match ty.to_ascii_lowercase().as_str() {
            "custom" => {
                let (value_type, name) = ValueType::from_ce_custom(
                    node.attribute("Customtype"),
                    node.attribute("RustNumericFormat"),
                    Some(bytes),
                )?;
                custom_name = name;
                if value_type.kind() == Kind::UnboundCustom {
                    let name = truncate_name(custom_name.as_deref().unwrap_or("未命名"));
                    self.warn(format!(
                        "{context}的自定义类型 {name} 缺少有效格式或宽度不符，请编辑字段重新绑定"
                    ));
                }
                (value_type.kind(), bytes)
            }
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
            "pointer" if nested => (Kind::Bytes, bytes),
            "pointer" => match bytes {
                4 => (if signed { Kind::I32 } else { Kind::U32 }, 1),
                8 => (if signed { Kind::I64 } else { Kind::U64 }, 1),
                _ => return Err(invalid("指针字段必须为 4 或 8 字节")),
            },
            _ => return Err(invalid("不支持该 Vartype")),
        };
        let value_type = if kind == Kind::UnboundCustom {
            ValueType::unbound_custom(bytes)
        } else {
            ValueType::new(kind, units)?
        };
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
                "Customtype",
                "RustNumericFormat",
                "Bytesize",
                "DisplayMethod",
                "RLECount",
                "Nested",
                "ChildStruct",
                "ChildStructStart",
                "ExpandChangesAddress",
            ],
            context,
        );
        if signed && !kind.is_numeric() && !custom && !nested {
            self.warn(format!(
                "{context}的有符号整数显示方式不适用于此类型，已忽略"
            ));
        }
        if node
            .children()
            .any(|node| node.is_element() && !(pointer && tag(node, "Structure")))
        {
            self.warn(format!("{context}已忽略未知的嵌套字段内容"));
        }
        let reference = if pointer {
            Some(self.read_reference(node, context, depth, count, nested && signed)?)
        } else {
            if [
                "Nested",
                "ChildStruct",
                "ChildStructStart",
                "ExpandChangesAddress",
            ]
            .iter()
            .any(|&name| node.has_attribute(name))
            {
                self.warn(format!("{context}不是指针，已忽略结构引用属性"));
            }
            None
        };
        self.total_fields += count;
        if self.total_fields > MAX_TOTAL_FIELDS {
            return Err(invalid("结构布局文件的字段总数超出上限"));
        }
        fields.extend((0..count).map(|index| StructureField {
            reference: reference.clone(),
            custom_name: custom_name.clone(),
            name: name.to_owned(),
            offset: offset + (index * bytes) as i64,
            value_type,
            show_hex,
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
