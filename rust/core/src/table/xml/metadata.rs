//! Explicit whitelist of portable CT data fields. Never copy XML fragments
//! from input to output, including arbitrary attributes or script bodies.
use super::*;
use crate::table::{
    DropDown, MAX_METADATA_BYTES, MAX_RECORD_HOTKEYS, RecordHotkey, RecordMeta, RecordOptions,
};

const OPTIONS: &[&str] = &[
    "moHideChildren",
    "moBindActivation",
    "moActivateChildrenAsWell",
    "moDeactivateChildrenAsWell",
    "moRecursiveSetValue",
    "moAllowManualCollapseAndExpand",
    "moManualExpandCollapse",
    "moAlwaysHideChildren",
];
const DROPDOWN: &[&str] = &["DescriptionOnly", "ReadOnly", "DisplayValueAsItem"];

fn switch(node: Node<'_, '_>, name: &str, default: bool) -> Result<bool> {
    match node.attribute(name) {
        Some("0") => Ok(false),
        Some("1") => Ok(true),
        None => Ok(default),
        _ => Err(Error::Invalid(format!("{name} 只接受 0 或 1"))),
    }
}

impl EntryParser {
    pub(super) fn metadata(&mut self, node: Node<'_, '_>, context: &str) -> Result<RecordMeta> {
        let mut data = RecordMeta::default();
        if let Some(raw) = field_text(node, "Color")? {
            let raw = raw.trim();
            if raw.is_empty() || raw.len() > 6 || !raw.bytes().all(|c| c.is_ascii_hexdigit()) {
                self.warn(format!("{context}忽略无效颜色 Color"));
            } else {
                data.color = u32::from_str_radix(raw, 16).ok();
            }
        }
        if let Some(options) = field(node, "Options")? {
            self.warn_attributes(options, OPTIONS, context);
            if options
                .children()
                .any(|child| child.is_element() || has_text(child))
            {
                self.warn(format!("{context}已忽略 Options 的嵌套内容"));
            }
            let linked = switch(options, "moBindActivation", false)?;
            data.options = RecordOptions {
                hide_children: switch(options, "moHideChildren", false)?,
                always_hide_children: switch(options, "moAlwaysHideChildren", false)?,
                manual_expand: switch(options, "moManualExpandCollapse", false)?,
                allow_manual_expand: switch(options, "moAllowManualCollapseAndExpand", false)?,
                activate_children: linked || switch(options, "moActivateChildrenAsWell", false)?,
                deactivate_children: linked
                    || switch(options, "moDeactivateChildrenAsWell", false)?,
                recursive_set_value: switch(options, "moRecursiveSetValue", false)?,
            };
        }
        if let Some(list) = field(node, "DropDownList")? {
            self.warn_attributes(list, DROPDOWN, context);
            let mut parsed = DropDown::parse(&scalar_text(list)?)?;
            parsed.read_only = switch(list, "ReadOnly", false)?;
            parsed.description_only = switch(list, "DescriptionOnly", false)?;
            parsed.display_as_item = switch(list, "DisplayValueAsItem", false)?;
            data.dropdown = Some(parsed);
        }
        if let Some(link) = field_text(node, "DropDownListLink")? {
            if link.trim().is_empty() || link.len() > MAX_METADATA_BYTES || data.dropdown.is_some()
            {
                return Err(invalid("下拉链接无效或与内联列表冲突"));
            }
            data.dropdown_link = Some(link.into_owned());
        }
        if let Some(keys) = field(node, "Hotkeys")? {
            self.warn_attributes(keys, &[], context);
            if keys.children().any(has_text) {
                self.warn(format!("{context}忽略 Hotkeys 中的文本"));
            }
            for child in keys.children().filter(Node::is_element) {
                if !is_tag(child, "Hotkey") {
                    self.warn(format!("{context}忽略 Hotkeys 中的未知节点"));
                    continue;
                }
                if data.hotkeys.len() >= MAX_RECORD_HOTKEYS {
                    self.warn(format!("{context}热键超出 32 个，已截断"));
                    break;
                }
                match self.hotkey(child, context) {
                    Ok(hotkey) => data.hotkeys.push(hotkey),
                    Err(err) => self.warn(format!("{context}跳过无效热键（{err}）")),
                }
            }
        }
        Ok(data)
    }

    fn hotkey(&mut self, node: Node<'_, '_>, context: &str) -> Result<RecordHotkey> {
        self.warn_attributes(node, &["Active", "OnlyWhileDown"], context);
        let enabled_in_file = switch(node, "Active", true)?;
        let only_while_down = switch(node, "OnlyWhileDown", false)?;
        let action = field_text(node, "Action")?
            .ok_or_else(|| invalid("热键缺少 Action"))?
            .parse()?;
        let value = field_text(node, "Value")?.unwrap_or_default().into_owned();
        let description = field_text(node, "Description")?
            .unwrap_or_default()
            .into_owned();
        let id = field_text(node, "ID")?
            .map(|id| {
                id.trim()
                    .parse::<u32>()
                    .map_err(|_| invalid("热键 ID 应为整数"))
            })
            .transpose()?;
        let key_container = field(node, "Keys")?.ok_or_else(|| invalid("热键缺少 Keys"))?;
        self.warn_attributes(key_container, &[], context);
        let mut keys = Vec::new();
        for child in key_container.children() {
            if has_text(child)
                || (child.is_element() && !is_tag(child, "Key"))
                || (child.is_element() && keys.len() >= 5)
            {
                return Err(invalid("热键组合有未知键或超出上限"));
            }
            if is_tag(child, "Key") {
                self.warn_attributes(child, &[], context);
                keys.push(
                    scalar_text(child)?
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| invalid("热键码不是整数"))?,
                );
            }
        }
        for child in node.children().filter(Node::is_element) {
            let name = child.tag_name().name();
            if child.tag_name().namespace().is_some()
                || !matches!(name, "Action" | "Value" | "Description" | "ID" | "Keys")
            {
                self.warn(format!("{context}忽略热键的 {name} 字段"));
            } else if name != "Keys" {
                self.warn_attributes(child, &[], context);
            }
        }
        let hotkey = RecordHotkey {
            id,
            action,
            keys,
            value,
            description,
            enabled_in_file,
            only_while_down,
        };
        hotkey.validate()?;
        Ok(hotkey)
    }
}

impl XmlWriter {
    /// Write boolean metadata only from statically known names.
    fn flags(&mut self, indent: usize, tag: &str, fields: &[(&str, bool)], inline: bool) {
        self.indent(indent);
        self.text.push('<');
        self.text.push_str(tag);
        for &(name, enabled) in fields {
            if enabled {
                self.text.push(' ');
                self.text.push_str(name);
                self.text.push_str("=\"1\"");
            }
        }
        if inline {
            self.text.push_str("/>\n");
        } else {
            self.text.push('>');
        }
        self.nodes += 2;
    }

    pub(super) fn metadata(&mut self, data: &RecordMeta, indent: usize) -> Result<()> {
        if let Some(color) = data.color {
            if color > 0xFF_FFFF {
                return Err(invalid("条目颜色应为六位十六进制 BBGGRR"));
            }
            self.field(indent, "Color", &format!("{color:06X}"))?;
        }
        let options = &data.options;
        if options != &RecordOptions::default() {
            self.flags(
                indent,
                "Options",
                &[
                    ("moHideChildren", options.hide_children),
                    ("moAlwaysHideChildren", options.always_hide_children),
                    ("moManualExpandCollapse", options.manual_expand),
                    (
                        "moAllowManualCollapseAndExpand",
                        options.allow_manual_expand,
                    ),
                    ("moActivateChildrenAsWell", options.activate_children),
                    ("moDeactivateChildrenAsWell", options.deactivate_children),
                    ("moRecursiveSetValue", options.recursive_set_value),
                ],
                true,
            );
        }
        if let Some(link) = &data.dropdown_link {
            if link.trim().is_empty() || link.len() > MAX_METADATA_BYTES || data.dropdown.is_some()
            {
                return Err(invalid("下拉链接无效或与内联列表冲突"));
            }
            self.field(indent, "DropDownListLink", link)?;
        }
        if let Some(list) = &data.dropdown {
            let text = list.as_text();
            if DropDown::parse(&text)?.items != list.items {
                return Err(invalid("下拉列表无法无损写入 CT"));
            }
            self.flags(
                indent,
                "DropDownList",
                &[
                    ("ReadOnly", list.read_only),
                    ("DescriptionOnly", list.description_only),
                    ("DisplayValueAsItem", list.display_as_item),
                ],
                false,
            );
            escape_xml(&mut self.text, &text, false)?;
            self.text.push_str("</DropDownList>\n");
            self.nodes += 1;
        }
        if data.hotkeys.len() > MAX_RECORD_HOTKEYS {
            return Err(invalid("每个条目最多支持 32 个热键"));
        }
        if !data.hotkeys.is_empty() {
            self.open(indent, "Hotkeys");
            for key in &data.hotkeys {
                key.validate()?;
                self.indent(indent + 1);
                self.text.push_str("<Hotkey");
                if !key.enabled_in_file {
                    self.text.push_str(" Active=\"0\"");
                }
                if key.only_while_down {
                    self.text.push_str(" OnlyWhileDown=\"1\"");
                }
                self.text.push_str(">\n");
                self.nodes += 2;
                self.field(indent + 2, "Action", key.action.ce_name())?;
                self.open(indent + 2, "Keys");
                for code in &key.keys {
                    self.field(indent + 3, "Key", &code.to_string())?;
                }
                self.close(indent + 2, "Keys");
                if !key.value.is_empty() {
                    self.field(indent + 2, "Value", &key.value)?;
                }
                if !key.description.is_empty() {
                    self.field(indent + 2, "Description", &key.description)?;
                }
                if let Some(id) = key.id {
                    self.field(indent + 2, "ID", &id.to_string())?;
                }
                self.close(indent + 1, "Hotkey");
                self.check_limits()?;
            }
            self.close(indent, "Hotkeys");
        }
        Ok(())
    }
}
