//! Explicit, bounded navigation through structures in the same capture.
//! A named edge never owns another graph node. Local children are trees shared
//! with the edit history, and loading a definition does not read any pointers.

use super::{MAX_STRUCTURE_SAMPLES, StructureField, StructureLayout};
use crate::{Error, Result, Snapshot, table::add_offset};
use std::sync::Arc;

pub const MAX_STRUCTURE_DEPTH: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StructureTarget {
    /// Pointer with no associated structure.
    #[default]
    None,
    Named(String),
    Local(Arc<StructureLayout>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructureReference {
    pub target: StructureTarget,
    pub nested: bool,
    pub child_start: i32,
    /// Preserved for CE. This application never auto-expands a pointer.
    pub expand_changes_address: bool,
    /// Inline bytes have no signedness, but CE stores a display selector for them.
    pub inline_signed: bool,
}

impl StructureReference {
    pub fn name(&self) -> Option<&str> {
        match &self.target {
            StructureTarget::None => None,
            StructureTarget::Named(name) => Some(name),
            StructureTarget::Local(layout) => Some(&layout.name),
        }
    }

    pub fn local(&self) -> Option<&StructureLayout> {
        match &self.target {
            StructureTarget::Local(layout) => Some(layout),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct ResolvedStructure<'a> {
    pub layout: &'a StructureLayout,
    pub bases: Vec<u64>,
}

fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}

fn named<'a>(layouts: &'a [StructureLayout], name: &str) -> Result<&'a StructureLayout> {
    if name.trim().is_empty() {
        return Err(invalid("结构引用没有名称"));
    }
    let name = name.to_lowercase();
    let mut matches = layouts
        .iter()
        .filter(|layout| layout.name.to_lowercase() == name);
    let layout = matches
        .next()
        .ok_or_else(|| invalid("找不到同一文件内的目标结构"))?;
    if matches.next().is_some() {
        return Err(invalid("同一文件内有重名结构，无法唯一确定目标"));
    }
    Ok(layout)
}

fn child_base(
    image: &Snapshot,
    base: u64,
    field: &StructureField,
    reference: &StructureReference,
) -> Result<u64> {
    let address = add_offset(base, field.offset)?;
    if reference.nested {
        // CE's Nested flag means the field itself is the child, not a pointer.
        image.offset(address)?;
        return Ok(address);
    }
    let pointer = match image.read(address, field.value_type.width())? {
        data @ [_, _, _, _] => u64::from(u32::from_le_bytes(data.try_into().unwrap())),
        data @ [_, _, _, _, _, _, _, _] => u64::from_le_bytes(data.try_into().unwrap()),
        _ => return Err(invalid("指针字段宽度必须为 4 或 8 字节")),
    };
    if pointer == 0 {
        return Err(invalid("空指针不能展开"));
    }
    image.offset(pointer)?;
    let target = add_offset(pointer, -i64::from(reference.child_start))?;
    image.offset(target)?;
    Ok(target)
}

/// Resolve exactly the requested zero-based field indices. All samples must
/// resolve. A linked list may revisit a layout at a different address, but
/// visiting the same (definition, address) twice in one sample is a cycle.
pub fn resolve_structure<'a>(
    layouts: &'a [StructureLayout],
    root: usize,
    image: &Snapshot,
    bases: &[u64],
    path: &[usize],
) -> Result<ResolvedStructure<'a>> {
    if bases.is_empty() || bases.len() > MAX_STRUCTURE_SAMPLES {
        return Err(invalid("结构比较需要 1 至 8 个基地址"));
    }
    if path.len() > MAX_STRUCTURE_DEPTH {
        return Err(invalid("结构引用最多展开 16 层"));
    }
    let mut current = layouts
        .get(root)
        .ok_or_else(|| invalid("结构编号超出范围"))?;
    let mut addresses = bases.to_vec();
    let mut seen = Vec::with_capacity(path.len());
    for (level, &index) in path.iter().enumerate() {
        let field = current
            .fields
            .get(index)
            .ok_or_else(|| Error::Invalid(format!("第 {} 层的字段编号超出范围", level + 1)))?;
        let reference = field
            .reference
            .as_ref()
            .ok_or_else(|| invalid("所选字段不是结构引用"))?;
        let next = match &reference.target {
            StructureTarget::None => return Err(invalid("指针未指定目标结构")),
            StructureTarget::Named(name) => named(layouts, name)?,
            StructureTarget::Local(layout) => layout,
        };
        seen.push((current, addresses.clone()));
        for (sample, address) in addresses.iter_mut().enumerate() {
            *address = child_base(image, *address, field, reference).map_err(|error| {
                Error::Invalid(format!(
                    "第 {} 层第 {} 个样本无法展开（{error}）",
                    level + 1,
                    sample + 1
                ))
            })?;
            if seen
                .iter()
                .any(|(layout, visited)| std::ptr::eq(*layout, next) && visited[sample] == *address)
            {
                return Err(Error::Invalid(format!(
                    "第 {} 个样本的引用形成循环，已停止展开",
                    sample + 1
                )));
            }
        }
        current = next;
    }
    Ok(ResolvedStructure {
        layout: current,
        bases: addresses,
    })
}
