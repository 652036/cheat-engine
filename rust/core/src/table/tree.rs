//! Transactional tree edits shared by the desktop and command line.

use super::{
    Address, AddressBase, MAX_TABLE_DEPTH, MAX_TABLE_ENTRIES, Table, TableEntry,
    address::{add_offset, lookup},
    invalid,
};
use crate::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordMove {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordOffset {
    Base,
    LastPointer,
}

impl Table {
    /// Construct a CT clipboard containing only the selected roots and their
    /// dependencies. Children of a selected parent are never duplicated.
    pub fn copy_records(&self, ids: &BTreeSet<u64>) -> Result<Table> {
        self.check_ids(ids)?;
        let entries = selected_roots(&self.entries, ids);
        let mut copy = Table {
            source: self.source.clone(),
            ..Default::default()
        };
        let mut budget = super::MAX_CT_BYTES;
        let mut names = BTreeMap::new();
        for row in self.iter() {
            names
                .entry(row.description.as_str())
                .and_modify(|found| *found = None)
                .or_insert(Some(row));
        }
        let mut included = BTreeSet::new();
        for entry in &entries {
            include_descendants(entry, &mut included);
        }
        for entry in entries {
            let mut detached = entry.clone();
            self.copy_dependencies(
                &mut detached,
                &mut copy.symbols,
                &names,
                &included,
                &mut budget,
            )?;
            copy.entries.push(detached);
        }
        copy.to_xml()?;
        Ok(copy)
    }

    fn copy_dependencies(
        &self,
        entry: &mut TableEntry,
        symbols: &mut BTreeMap<String, Address>,
        names: &BTreeMap<&str, Option<&TableEntry>>,
        ids: &BTreeSet<u64>,
        budget: &mut usize,
    ) -> Result<()> {
        if let Some(address) = entry.address.as_ref() {
            let mut reference = address;
            while let AddressBase::Module { name, .. } = &reference.base {
                let Some(definition) = lookup(&self.symbols, name)? else {
                    break;
                };
                if lookup(symbols, name)?.is_some() {
                    break;
                }
                let key = self
                    .symbols
                    .keys()
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .ok_or_else(|| invalid("找不到地址表符号"))?;
                symbols.insert(key.clone(), definition.clone());
                reference = definition;
            }
        }
        // Links to records outside a copied selection would otherwise silently
        // take on the meaning of an unrelated record in the receiving table.
        if let Some(name) = &entry.metadata.dropdown_link {
            let mut target = names
                .get(name.as_str())
                .copied()
                .flatten()
                .ok_or_else(|| invalid("链接的下拉列表不存在或名称不唯一"))?;
            if !ids.contains(&target.id) {
                let mut visited = BTreeSet::new();
                while let Some(next) = &target.metadata.dropdown_link {
                    if !visited.insert(target.id) || visited.len() > 64 {
                        return Err(invalid("下拉列表链接形成循环或过深"));
                    }
                    target = names
                        .get(next.as_str())
                        .copied()
                        .flatten()
                        .ok_or_else(|| invalid("链接的下拉列表不存在或名称不唯一"))?;
                }
                let list = target
                    .metadata
                    .dropdown
                    .as_ref()
                    .ok_or_else(|| invalid("链接的条目没有下拉列表"))?;
                // Do not let many short links multiply a single large list
                // into an unbounded allocation before the XML size check.
                let size = list
                    .items
                    .iter()
                    .map(|item| item.value.len() + item.label.len() + std::mem::size_of_val(item))
                    .sum::<usize>();
                *budget = budget
                    .checked_sub(size)
                    .ok_or_else(|| invalid("展开下拉列表后剪贴板过大"))?;
                entry.metadata.dropdown_link = None;
                entry.metadata.dropdown = Some(list.clone());
            }
        }
        for child in &mut entry.children {
            self.copy_dependencies(child, symbols, names, ids, budget)?;
        }
        Ok(())
    }

    /// Insert new entries, always allocating fresh CE-compatible IDs, in the
    /// same order as the input. See insert_records for clipboard transfers.
    pub fn append_records(
        &mut self,
        parent: Option<u64>,
        entries: Vec<TableEntry>,
    ) -> Result<Vec<u64>> {
        self.insert_records(
            parent,
            Table {
                entries,
                ..Default::default()
            },
        )
    }

    pub fn insert_records(
        &mut self,
        parent: Option<u64>,
        mut additions: Table,
    ) -> Result<Vec<u64>> {
        if additions.entries.is_empty() {
            return Err(invalid("没有可添加的条目"));
        }
        let mut used: BTreeSet<_> = self.iter().map(|r| r.id).collect();
        if used.len() + additions.iter().count() > MAX_TABLE_ENTRIES {
            return Err(invalid("新增后地址表将超过 20,000 项"));
        }
        self.disambiguate_links(&mut additions)?;
        let mut cursor = used.last().map_or(0, |id| id.saturating_add(1));
        for entry in &mut additions.entries {
            assign_ids(entry, &mut used, &mut cursor, 1)?;
        }
        let ids = additions.entries.iter().map(|entry| entry.id).collect();
        self.transaction(|table| {
            for (name, definition) in additions.symbols {
                if let Some(existing) = lookup(&table.symbols, &name)? {
                    if *existing != definition {
                        return Err(Error::Invalid(format!(
                            "符号 {name} 与当前地址表中的定义冲突"
                        )));
                    }
                } else {
                    table.symbols.insert(name, definition);
                }
            }
            table.source.protected.extend(additions.source.protected);
            table.extend_children(parent, additions.entries)?;
            Ok(ids)
        })
    }

    /// Leave unrelated duplicate descriptions intact. When a pasted name
    /// would break a link in either document, rename the incoming definition
    /// and redirect only links from that same incoming subtree.
    fn disambiguate_links(&self, additions: &mut Table) -> Result<()> {
        let referenced = self
            .iter()
            .chain(additions.iter())
            .filter_map(|r| r.metadata.dropdown_link.as_deref())
            .collect::<BTreeSet<_>>();
        if referenced.is_empty() {
            return Ok(());
        }
        let existing = self
            .iter()
            .map(|r| r.description.as_str())
            .collect::<BTreeSet<_>>();
        let mut taken = existing
            .iter()
            .map(|s| s.to_string())
            .chain(additions.iter().map(|r| r.description.clone()))
            .collect::<BTreeSet<_>>();
        let mut redirects = BTreeMap::new();
        for row in additions.iter() {
            let name = row.description.as_str();
            if !referenced.contains(name) || !existing.contains(name) {
                continue;
            }
            if redirects.contains_key(name) {
                return Err(invalid("多条同名记录无法确定下拉列表链接指向"));
            }
            let replacement = (2..)
                .map(|i| format!("{name} ({i})"))
                .find(|candidate| taken.insert(candidate.clone()))
                .ok_or_else(|| invalid("无法分配下拉列表名称"))?;
            redirects.insert(name.to_owned(), replacement);
        }
        fn redirect(rows: &mut [TableEntry], names: &BTreeMap<String, String>) {
            for row in rows {
                if let Some(new) = names.get(&row.description) {
                    row.description.clone_from(new);
                }
                if let Some(link) = &mut row.metadata.dropdown_link
                    && let Some(new) = names.get(link)
                {
                    link.clone_from(new);
                }
                redirect(&mut row.children, names);
            }
        }
        redirect(&mut additions.entries, &redirects);
        Ok(())
    }

    /// Replace only the selected record's definition. Keep its ID, position
    /// and descendants, and redirect dependent enum links on a unique rename.
    pub fn replace_record(&mut self, id: u64, mut replacement: TableEntry) -> Result<()> {
        let original = self
            .entry(id)
            .ok_or_else(|| invalid("要编辑的条目不存在"))?;
        let name = &original.description;
        let changed = name != &replacement.description;
        let linked = self
            .iter()
            .any(|entry| entry.metadata.dropdown_link.as_ref() == Some(name));
        if linked
            && (replacement.metadata.dropdown.is_none()
                && replacement.metadata.dropdown_link.is_none())
        {
            return Err(invalid("仍有条目链接此下拉列表，移除前请解除链接"));
        }
        if changed
            && linked
            && (replacement.description.trim().is_empty()
                || self.iter().filter(|r| r.description == *name).count() != 1
                || self
                    .iter()
                    .any(|r| r.description == replacement.description))
        {
            return Err(invalid("下拉列表目标需要非空且唯一的描述"));
        }
        if changed
            && self
                .iter()
                .any(|r| r.description == replacement.description)
            && self
                .iter()
                .any(|r| r.metadata.dropdown_link.as_ref() == Some(&replacement.description))
        {
            return Err(invalid("新描述将与已有下拉列表目标重名"));
        }
        let name = name.clone();
        self.transaction(|table| {
            if changed && linked {
                fn redirect(rows: &mut [TableEntry], old: &str, new: &str) {
                    for row in rows {
                        if row.metadata.dropdown_link.as_deref() == Some(old) {
                            row.metadata.dropdown_link = Some(new.to_owned());
                        }
                        if !row.children.is_empty() {
                            redirect(&mut row.children, old, new);
                        }
                    }
                }
                redirect(&mut table.entries, &name, &replacement.description);
            }
            let target = table
                .entry_mut(id)
                .ok_or_else(|| invalid("要编辑的条目不存在"))?;
            replacement.id = id;
            replacement.children = std::mem::take(&mut target.children);
            *target = replacement;
            table.dropdown(id)?;
            Ok(())
        })
    }

    /// Duplicate selected roots next to their originals, even when selected
    /// siblings are spread across multiple address groups.
    pub fn duplicate_records(&mut self, ids: &BTreeSet<u64>) -> Result<Vec<u64>> {
        let mut additions = self.copy_records(ids)?;
        self.disambiguate_links(&mut additions)?;
        let mut used = self.iter().map(|entry| entry.id).collect::<BTreeSet<_>>();
        if used.len() + additions.iter().count() > MAX_TABLE_ENTRIES {
            return Err(invalid("创建副本后地址表将超过 20,000 项"));
        }
        let mut next = used.last().map_or(0, |id| id.saturating_add(1));
        let mut result = Vec::new();
        let mut copies = BTreeMap::new();
        for mut row in additions.entries {
            let old = row.id;
            assign_ids(&mut row, &mut used, &mut next, 1)?;
            result.push(row.id);
            copies.insert(old, row);
        }
        fn insert(rows: &mut Vec<TableEntry>, copies: &mut BTreeMap<u64, TableEntry>) {
            for mut entry in std::mem::take(rows) {
                let copy = copies.remove(&entry.id);
                if copy.is_none() && !entry.children.is_empty() {
                    insert(&mut entry.children, copies);
                }
                rows.push(entry);
                if let Some(copy) = copy {
                    rows.push(copy);
                }
            }
        }
        self.transaction(|table| {
            insert(&mut table.entries, &mut copies);
            Ok(result)
        })
    }

    pub fn remove_records(&mut self, ids: &BTreeSet<u64>) -> Result<()> {
        self.check_ids(ids)?;
        self.transaction(|table| {
            let mut removed = Table::default();
            extract_selected(&mut table.entries, ids, &mut removed.entries);
            let names = removed
                .iter()
                .map(|entry| entry.description.as_str())
                .collect::<BTreeSet<_>>();
            if let Some(row) = table.iter().find(|entry| {
                entry
                    .metadata
                    .dropdown_link
                    .as_deref()
                    .is_some_and(|name| names.contains(name))
            }) {
                return Err(Error::Invalid(format!(
                    "条目 #{} 仍链接待删除的下拉列表，请先解除链接或一并选择",
                    row.id
                )));
            }
            Ok(())
        })
    }

    /// Move selected records to a different group, preserving subtree IDs.
    /// The parent must remain in the tree after extracting the selection.
    pub fn reparent_records(&mut self, ids: &BTreeSet<u64>, parent: Option<u64>) -> Result<()> {
        self.check_ids(ids)?;
        self.transaction(|table| {
            let mut selected = Vec::new();
            extract_selected(&mut table.entries, ids, &mut selected);
            table.extend_children(parent, selected)
        })
    }

    /// Shift each contiguous selected sibling block by a single position.
    pub fn reorder_records(&mut self, ids: &BTreeSet<u64>, direction: RecordMove) -> Result<()> {
        self.check_ids(ids)?;
        reorder(&mut self.entries, ids, direction);
        Ok(())
    }

    /// Adjust a direct address or pointer root or the last pointer step.
    /// Only explicitly selected entries are changed.
    pub fn relocate_records(
        &mut self,
        ids: &BTreeSet<u64>,
        delta: i64,
        which: RecordOffset,
    ) -> Result<()> {
        self.check_ids(ids)?;
        self.transaction(|table| {
            for id in ids {
                let entry = table
                    .entry_mut(*id)
                    .ok_or_else(|| invalid("要调整的条目已移除"))?;
                let address = entry
                    .address
                    .as_mut()
                    .ok_or_else(|| Error::Invalid(format!("条目 #{id} 没有地址")))?;
                let adjust = |offset: &mut i64| -> Result<()> {
                    *offset = offset
                        .checked_add(delta)
                        .ok_or_else(|| invalid("地址偏移超出有符号 64 位范围"))?;
                    Ok(())
                };
                match which {
                    RecordOffset::Base => match &mut address.base {
                        AddressBase::Absolute(base) => *base = add_offset(*base, delta)?,
                        AddressBase::ZeroPlaceholder if delta != 0 => {
                            address.base = AddressBase::Absolute(add_offset(0, delta)?)
                        }
                        AddressBase::ZeroPlaceholder => {}
                        AddressBase::Parent(offset) | AddressBase::Module { offset, .. } => {
                            adjust(offset)?
                        }
                    },
                    RecordOffset::LastPointer => {
                        let last = address
                            .offsets
                            .last_mut()
                            .ok_or_else(|| Error::Invalid(format!("条目 #{id} 没有指针偏移")))?;
                        adjust(last)?;
                        i32::try_from(*last)
                            .map_err(|_| invalid("最后一级指针偏移超出 CE 有符号 32 位范围"))?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Apply an edit to a temporary table and validate all CT limits first.
    pub fn transaction<T>(&mut self, edit: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let mut candidate = self.clone();
        let result = edit(&mut candidate)?;
        candidate.to_xml()?;
        *self = candidate;
        Ok(result)
    }

    fn extend_children(&mut self, parent: Option<u64>, items: Vec<TableEntry>) -> Result<()> {
        if let Some(id) = parent {
            self.entry_mut(id)
                .ok_or_else(|| invalid("目标父条目不存在或将形成循环"))?
                .children
                .extend(items);
        } else {
            if items.iter().any(|r| {
                matches!(
                    r.address.as_ref().map(|a| &a.base),
                    Some(AddressBase::Parent(_))
                )
            }) {
                return Err(invalid("相对地址条目只能添加到父条目下"));
            }
            self.entries.extend(items);
        }
        Ok(())
    }

    pub(super) fn check_ids(&self, ids: &BTreeSet<u64>) -> Result<()> {
        if ids.is_empty() {
            return Err(invalid("请先选择地址条目"));
        }
        let mut missing = ids.clone();
        for record in self.iter() {
            missing.remove(&record.id);
        }
        if let Some(id) = missing.first() {
            return Err(Error::Invalid(format!("地址表无编号为 {id} 的条目")));
        }
        Ok(())
    }
}

fn assign_ids(
    entry: &mut TableEntry,
    used: &mut BTreeSet<u64>,
    cursor: &mut u64,
    depth: usize,
) -> Result<()> {
    if depth > MAX_TABLE_DEPTH {
        return Err(invalid("地址表分组嵌套过深"));
    }
    if *cursor > i32::MAX as u64 {
        *cursor = 0;
    }
    while !used.insert(*cursor) {
        *cursor += 1;
    }
    entry.id = *cursor;
    *cursor += 1;
    for child in &mut entry.children {
        assign_ids(child, used, cursor, depth + 1)?;
    }
    Ok(())
}

fn include_descendants(entry: &TableEntry, ids: &mut BTreeSet<u64>) {
    ids.insert(entry.id);
    for child in &entry.children {
        include_descendants(child, ids);
    }
}

fn selected_roots<'a>(entries: &'a [TableEntry], ids: &BTreeSet<u64>) -> Vec<&'a TableEntry> {
    let mut roots = Vec::new();
    for entry in entries {
        if ids.contains(&entry.id) {
            roots.push(entry);
        } else if !entry.children.is_empty() {
            roots.extend(selected_roots(&entry.children, ids));
        }
    }
    roots
}

fn extract_selected(entries: &mut Vec<TableEntry>, ids: &BTreeSet<u64>, out: &mut Vec<TableEntry>) {
    let old = std::mem::take(entries);
    for mut entry in old {
        if ids.contains(&entry.id) {
            out.push(entry);
        } else {
            extract_selected(&mut entry.children, ids, out);
            entries.push(entry);
        }
    }
}

fn reorder(entries: &mut [TableEntry], ids: &BTreeSet<u64>, direction: RecordMove) {
    for entry in entries.iter_mut().filter(|entry| !ids.contains(&entry.id)) {
        reorder(&mut entry.children, ids, direction);
    }
    if entries.len() < 2 {
        return;
    }
    if direction == RecordMove::Up {
        for i in 1..entries.len() {
            if ids.contains(&entries[i].id) && !ids.contains(&entries[i - 1].id) {
                entries.swap(i, i - 1);
            }
        }
    } else {
        for i in (0..entries.len() - 1).rev() {
            if ids.contains(&entries[i].id) && !ids.contains(&entries[i + 1].id) {
                entries.swap(i, i + 1);
            }
        }
    }
}
