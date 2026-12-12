use super::*;
use crate::{save_bytes, table::escape_xml};
use std::fmt::Write as _;

impl StructureImport {
    /// Save the complete, ordered set. Local children stay under their parent.
    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        if let Some(source) = &self.protected_source {
            crate::table::check_xml_destination(
                source,
                path,
                overwrite,
                "原文件包含 CSX 无法完整保留的内容，请另存为新文件",
            )?;
        }
        save_bytes(path, self.to_xml()?.as_bytes(), overwrite)
    }

    pub fn to_xml(&self) -> Result<String> {
        StructureLayout::validate_set(&self.layouts)?;
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<Structures>\n");
        for layout in &self.layouts {
            xml.push_str("  ");
            layout.append_xml(&mut xml)?;
            xml.push('\n');
        }
        xml.push_str("</Structures>\n");
        check_size(&xml)?;
        Ok(xml)
    }
}

fn check_size(xml: &str) -> Result<()> {
    if xml.len() > MAX_CT_BYTES {
        return Err(invalid("结构布局 XML 超出 16 MiB 上限"));
    }
    Ok(())
}

impl StructureLayout {
    /// Include local definitions when validating a complete CT or CSX.
    /// Returns (structure count, field count) for bounded XML node accounting.
    pub fn validate_set(layouts: &[Self]) -> Result<(usize, usize)> {
        if layouts.len() > MAX_LAYOUTS {
            return Err(invalid("结构布局数量超出上限"));
        }
        let mut stack: Vec<_> = layouts.iter().map(|layout| (layout, 0)).collect();
        let mut structure_count = 0;
        let mut fields = 0;
        while let Some((layout, depth)) = stack.pop() {
            if depth > MAX_STRUCTURE_DEPTH {
                return Err(invalid("内嵌结构定义超过 16 层"));
            }
            if layout.fields.len() > MAX_STRUCTURE_FIELDS {
                return Err(invalid("结构字段数量超出上限"));
            }
            fields += layout.fields.len();
            if fields > MAX_TOTAL_FIELDS {
                return Err(invalid("结构布局文件的字段总数超出上限"));
            }
            structure_count += 1;
            for local in layout
                .fields
                .iter()
                .filter_map(|field| field.reference.as_ref()?.local())
            {
                stack.push((local, depth + 1));
            }
        }
        Ok((structure_count, fields))
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        save_bytes(path, self.to_xml()?.as_bytes(), overwrite)
    }

    /// Export one layout in CE's standalone CSX format.
    pub fn to_xml(&self) -> Result<String> {
        let fragment = self.to_xml_fragment()?;
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<Structures>
  {fragment}
</Structures>
"#
        );
        check_size(&xml)?;
        Ok(xml)
    }

    /// Encode just one inert Structure element for a multi-layout CSX or CT.
    pub fn to_xml_fragment(&self) -> Result<String> {
        Self::validate_set(std::slice::from_ref(self))?;
        let mut xml = String::new();
        self.append_xml(&mut xml)?;
        Ok(xml)
    }

    fn append_xml(&self, xml: &mut String) -> Result<()> {
        if self.name.len() > MAX_NAME_BYTES {
            return Err(invalid("结构布局名称超出长度限制"));
        }
        xml.push_str("<Structure Name=\"");
        escape_xml(xml, &self.name, true)?;
        let has_local = self.fields.iter().any(|field| {
            field
                .reference
                .as_ref()
                .and_then(StructureReference::local)
                .is_some()
        });
        xml.push_str(if has_local {
            "\" DoNotSaveLocal=\"0"
        } else {
            "\" DoNotSaveLocal=\"1"
        });
        xml.push_str("\" AutoCreate=\"0\" AutoCreateStructsize=\"4096\" AutoDestroy=\"0\" AutoFill=\"0\" DefaultHex=\"0\" RLECompression=\"0\">\n    <Elements>\n");
        for (index, field) in self.fields.iter().enumerate() {
            let offset = i32::try_from(field.offset).map_err(|_| {
                Error::Invalid(format!(
                    "第 {} 个字段的偏移超出 CSX 有符号 32 位范围",
                    index + 1
                ))
            })?;
            if field.name.len() > MAX_NAME_BYTES
                || !(1..=MAX_STRUCTURE_FIELD_BYTES).contains(&field.value_type.width())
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
                Kind::Custom(_) | Kind::UnboundCustom => ("Custom", false),
                Kind::Bytes => ("Array of byte", false),
                Kind::Utf8 => ("String", false),
                Kind::Utf16 => ("Unicode String", false),
                other => {
                    return Err(Error::Invalid(format!(
                        "第 {} 个字段的类型 {other} 无法用 CSX 表示",
                        index + 1
                    )));
                }
            };
            let (kind, signed) = if let Some(reference) = &field.reference {
                let valid = if reference.nested {
                    field.value_type.kind() == Kind::Bytes
                } else {
                    matches!(
                        field.value_type.kind(),
                        Kind::U32 | Kind::I32 | Kind::U64 | Kind::I64
                    )
                };
                if !valid {
                    return Err(invalid("结构引用与字段存储类型不符"));
                }
                ("Pointer", signed || reference.inline_signed)
            } else {
                (kind, signed)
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
            escape_xml(xml, &field.name, true)?;
            xml.push('"');
            if let Some(name) = field
                .value_type
                .ce_custom_name(field.custom_name.as_deref())?
            {
                xml.push_str(" Customtype=\"");
                escape_xml(xml, &name, true)?;
                xml.push('"');
            }
            if let Kind::Custom(format) = field.value_type.kind() {
                write!(xml, " RustNumericFormat=\"{format}\"").unwrap();
            }
            if let Some(reference) = &field.reference {
                if reference.nested {
                    xml.push_str(" Nested=\"1\"");
                }
                if reference.expand_changes_address {
                    xml.push_str(" ExpandChangesAddress=\"1\"");
                }
                if reference.child_start != 0 {
                    write!(xml, " ChildStructStart=\"{}\"", reference.child_start).unwrap();
                }
                match &reference.target {
                    StructureTarget::None => (),
                    StructureTarget::Named(name) => {
                        if name.len() > MAX_NAME_BYTES {
                            return Err(invalid("ChildStruct 目标名称过长"));
                        }
                        xml.push_str(" ChildStruct=\"");
                        escape_xml(xml, name, true)?;
                        xml.push('"');
                    }
                    StructureTarget::Local(child) => {
                        xml.push_str(">\n        ");
                        child.append_xml(xml)?;
                        xml.push_str("\n      </Element>\n");
                        check_size(xml)?;
                        continue;
                    }
                }
            }
            xml.push_str("/>\n");
            check_size(xml)?;
        }
        xml.push_str("    </Elements>\n  </Structure>");
        check_size(xml)
    }
}
