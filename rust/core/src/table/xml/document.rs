use super::*;
use crate::{
    StructureLayout,
    table::{MAX_TABLE_SYMBOLS, address::validate_name},
};
use std::collections::BTreeMap;

pub(super) const MAX_COMMENTS_BYTES: usize = 1024 * 1024;

impl EntryParser {
    pub(super) fn document_metadata(
        &mut self,
        root: Node<'_, '_>,
        table: &mut Table,
    ) -> Result<()> {
        if let Some(node) = field(root, "Comments")? {
            self.warn_attributes(node, &[], "Comments");
            let text = scalar_text(node)?;
            if text.len() > MAX_COMMENTS_BYTES {
                return Err(invalid("表注释长度超出 1 MiB 上限"));
            }
            table.comments = text.into_owned();
        }
        if let Some(node) = field(root, "UserdefinedSymbols")? {
            table.symbols = self.symbols(node)?;
        }
        if let Some(node) = field(root, "Structures")? {
            match StructureLayout::parse_embedded(node) {
                Ok(import) => {
                    for warning in import.warnings {
                        self.warn(warning);
                    }
                    table.structures = import.layouts;
                }
                Err(err) => self.warn(format!("无法导入 Structures（{err}）")),
            }
        }
        Ok(())
    }

    fn symbols(&mut self, node: Node<'_, '_>) -> Result<BTreeMap<String, Address>> {
        self.warn_attributes(node, &[], "UserdefinedSymbols");
        let mut symbols = BTreeMap::new();
        let mut reserved = BTreeSet::new();
        for (index, child) in node.children().filter(Node::is_element).enumerate() {
            if index >= MAX_TABLE_SYMBOLS {
                return Err(invalid("自定义符号超出 4096 个上限"));
            }
            if !is_tag(child, "SymbolEntry") {
                self.warn("UserdefinedSymbols 已跳过未知节点".to_owned());
                continue;
            }
            self.warn_attributes(child, &[], "SymbolEntry");
            for part in child.children().filter(Node::is_element) {
                if !is_tag(part, "Name") && !is_tag(part, "Address") {
                    self.warn("UserdefinedSymbols 忽略不支持的符号属性".to_owned());
                } else {
                    self.warn_attributes(part, &[], "SymbolEntry");
                }
            }
            match symbol(child) {
                Ok((name, address)) => {
                    if !reserved.insert(name.to_ascii_lowercase()) {
                        return Err(invalid("UserdefinedSymbols 中存在重名符号"));
                    }
                    symbols.insert(name, address);
                }
                Err(error) => self.warn(format!(
                    "UserdefinedSymbols 已跳过第 {} 个符号（{error}）",
                    index + 1
                )),
            }
        }
        if node.children().any(has_text) {
            self.warn("忽略 UserdefinedSymbols 下无标签的文本".to_owned());
        }
        Ok(symbols)
    }
}

fn symbol(node: Node<'_, '_>) -> Result<(String, Address)> {
    let name = field_text(node, "Name")?.ok_or_else(|| invalid("缺少符号名"))?;
    validate_name(&name)?;
    let address =
        Address::parse(&field_text(node, "Address")?.ok_or_else(|| invalid("符号缺少表达式"))?)?;
    if matches!(address.base, AddressBase::Parent(_)) {
        return Err(invalid("自定义符号没有父地址"));
    }
    Ok((name.into_owned(), address))
}

impl XmlWriter {
    pub(super) fn document_metadata(&mut self, table: &Table) -> Result<()> {
        if table.symbols.len() > MAX_TABLE_SYMBOLS {
            return Err(invalid("自定义符号超出 4096 个上限"));
        }
        if !table.symbols.is_empty() {
            self.open(1, "UserdefinedSymbols");
            let mut names = BTreeSet::new();
            for (name, address) in &table.symbols {
                validate_name(name)?;
                if !names.insert(name.to_ascii_lowercase()) {
                    return Err(invalid("自定义符号重名"));
                }
                if address.offsets.len() > MAX_POINTER_OFFSETS
                    || matches!(address.base, AddressBase::Parent(_))
                {
                    return Err(invalid("符号不能使用父地址或过长的指针链"));
                }
                let expression = address.expression();
                if Address::parse(&expression)? != *address {
                    return Err(invalid("自定义符号地址无法无损保存"));
                }
                self.open(2, "SymbolEntry");
                self.field(3, "Name", name)?;
                self.field(3, "Address", &expression)?;
                self.close(2, "SymbolEntry");
                self.check_limits()?;
            }
            self.close(1, "UserdefinedSymbols");
        }
        if !table.structures.is_empty() {
            let (count, fields) = StructureLayout::validate_set(&table.structures)?;
            self.nodes += 8 * count as u32 + 3 * fields as u32;
            self.text.push_str("  <Structures StructVersion=\"2\">\n");
            self.nodes += 2;
            for structure in &table.structures {
                let fragment = structure.to_xml_fragment()?;
                self.text.push_str("    ");
                self.text.push_str(&fragment);
                self.text.push('\n');
                self.check_limits()?;
            }
            self.close(1, "Structures");
        }
        if !table.comments.is_empty() {
            if table.comments.len() > MAX_COMMENTS_BYTES {
                return Err(invalid("表注释长度超出 1 MiB 上限"));
            }
            self.field(1, "Comments", &table.comments)?;
        }
        Ok(())
    }
}
