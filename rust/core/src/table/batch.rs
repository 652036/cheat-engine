//! Batch edits and value locks share the same checked byte planner. No state
//! from these runtime objects is read from or written to an address table.

mod patches;

use super::{ModuleMap, Table, TableEntry, entry_type, invalid};
use crate::{Error, Kind, Number, Patch, Result, Snapshot, ValueType};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_RECORD_BATCH: usize = 4096;
pub const MAX_RECORD_BATCH_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_FREEZES: usize = 64;

/// Borrow the same image and symbol map for every read in an operation. The
/// owner still decides whether and where to commit the resulting patches.
#[derive(Clone, Copy)]
pub struct BoundTable<'a> {
    pub table: &'a Table,
    pub image: &'a Snapshot,
    pub pointer_width: usize,
    pub modules: &'a ModuleMap,
}

impl Table {
    pub fn bind<'a>(
        &'a self,
        image: &'a Snapshot,
        pointer_width: usize,
        modules: &'a ModuleMap,
    ) -> BoundTable<'a> {
        BoundTable {
            table: self,
            image,
            pointer_width,
            modules,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordValues {
    fields: BTreeMap<u64, FieldValue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FieldValue {
    ty: ValueType,
    bytes: Vec<u8>,
}

struct Located<'a> {
    entry: &'a TableEntry,
    address: u64,
    field: FieldValue,
}

impl<'a> BoundTable<'a> {
    pub fn capture(self, ids: &BTreeSet<u64>) -> Result<RecordValues> {
        let fields = self
            .selected(ids)?
            .into_iter()
            .map(|value| (value.entry.id, value.field))
            .collect();
        Ok(RecordValues { fields })
    }

    pub fn edits(self, values: &BTreeMap<u64, String>) -> Result<Vec<Patch>> {
        let selected = self.selected(&values.keys().copied().collect())?;
        let mut parts = Vec::with_capacity(selected.len());
        for located in selected {
            let id = located.entry.id;
            let patch = self.table.edit_at(
                located.entry,
                located.address,
                &located.field.bytes,
                &values[&id],
            )?;
            parts.push(Part {
                id,
                patch,
                ty: located.field.ty,
            });
        }
        coalesce(self.image, parts).checked()
    }

    pub fn restore(self, values: &RecordValues) -> Result<Vec<Patch>> {
        let selected = self.selected(&values.ids().collect())?;
        let mut parts = Vec::with_capacity(selected.len());
        for located in selected {
            parts.push(self.part(
                located.entry,
                located.address,
                &located.field,
                &values.fields[&located.entry.id],
            )?);
        }
        coalesce(self.image, parts).checked()
    }

    /// Walk the tree once for a batch. Scanning the entire CT separately for
    /// each selected ID makes late selections quadratic on large documents.
    fn selected(self, ids: &BTreeSet<u64>) -> Result<Vec<Located<'a>>> {
        if ids.is_empty() {
            return Err(invalid("请先选择地址条目"));
        }
        if ids.len() > MAX_RECORD_BATCH {
            return Err(invalid("批量读写最多处理 4096 个值"));
        }
        let mut total = 0;
        let mut selected = Vec::with_capacity(ids.len());
        let mut missing = ids.clone();
        let mut ancestors = Vec::new();
        let mut stack = vec![self.table.entries.iter()];
        while let Some(iter) = stack.last_mut() {
            let Some(entry) = iter.next() else {
                stack.pop();
                ancestors.pop();
                continue;
            };
            if missing.remove(&entry.id) {
                let ty = entry_type(entry)?;
                total += ty.width();
                if total > MAX_RECORD_BATCH_BYTES {
                    return Err(invalid("所选条目的总宽度超出 8 MiB 上限"));
                }
                let expr = entry
                    .address
                    .as_ref()
                    .ok_or_else(|| invalid("条目没有地址"))?;
                let address = self.table.resolve_ancestry(
                    expr,
                    &ancestors,
                    self.image,
                    self.pointer_width,
                    self.modules,
                )?;
                let bytes = self.image.read(address, ty.width())?.to_vec();
                selected.push(Located {
                    entry,
                    address,
                    field: FieldValue { ty, bytes },
                });
                if missing.is_empty() {
                    break;
                }
            }
            if !entry.children.is_empty() {
                if stack.len() >= super::MAX_TABLE_DEPTH {
                    return Err(invalid("地址表分组嵌套过深"));
                }
                ancestors.push(entry);
                stack.push(entry.children.iter());
            }
        }
        if let Some(id) = missing.first() {
            return Err(Error::Invalid(format!("地址表无编号为 {id} 的条目")));
        }
        Ok(selected)
    }

    fn current(self, id: u64) -> Result<Located<'a>> {
        let (entry, address) =
            self.table
                .locate(id, self.image, self.pointer_width, self.modules)?;
        let ty = entry_type(entry)?;
        let bytes = self.image.read(address, ty.width())?.to_vec();
        Ok(Located {
            entry,
            address,
            field: FieldValue { ty, bytes },
        })
    }

    fn part(
        self,
        entry: &TableEntry,
        address: u64,
        current: &FieldValue,
        desired: &FieldValue,
    ) -> Result<Part> {
        let id = entry.id;
        if desired.ty != current.ty {
            return Err(Error::Invalid(format!("条目 #{id} 已改变类型，请重新记录")));
        }
        let ty = desired.ty;
        if let Some(list) = self.table.dropdown_for(entry)?
            && list.read_only
        {
            let raw = entry.format_value(&desired.bytes)?;
            let permitted = list.edit_value(entry, &raw, &current.bytes)?;
            // In a saved checkpoint the input is already a literal, not a
            // display label. A label collision must never bypass read-only.
            if permitted != raw {
                return Err(invalid("原值不在只读下拉列表中"));
            }
        }
        Ok(Part {
            id,
            patch: Patch {
                address,
                bytes: desired.bytes.clone(),
            },
            ty,
        })
    }
}

impl RecordValues {
    pub fn len(&self) -> usize {
        self.fields.len()
    }
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.fields.keys().copied()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FreezeMode {
    #[default]
    Exact,
    AllowIncrease,
    AllowDecrease,
}

impl FreezeMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Exact => "冻结",
            Self::AllowIncrease => "只增",
            Self::AllowDecrease => "只减",
        }
    }

    fn accept(self, baseline: &FieldValue, current: &FieldValue) -> Result<bool> {
        if baseline.ty != current.ty {
            return Err(invalid("冻结条目类型已改变，请重新冻结"));
        }
        if self == Self::Exact {
            return Ok(false);
        }
        let (a, b) = (
            baseline.ty.number(&baseline.bytes)?,
            current.ty.number(&current.bytes)?,
        );
        // Integer comparisons never pass through floating point.
        let order = match (a, b) {
            (Number::Int(old), Number::Int(new)) => new.cmp(&old),
            (Number::Float(old), Number::Float(new)) if old.is_finite() && new.is_finite() => {
                new.total_cmp(&old)
            }
            _ => return Err(invalid("单向冻结只支持有限数值")),
        };
        Ok(match self {
            Self::Exact => false,
            Self::AllowIncrease => order.is_gt(),
            Self::AllowDecrease => order.is_lt(),
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct FreezeBook {
    records: BTreeMap<u64, (FreezeMode, FieldValue)>,
}

#[derive(Debug, Default)]
pub struct FreezePlan {
    pub patches: Vec<Patch>,
    pub errors: BTreeMap<u64, String>,
}

impl FreezePlan {
    fn checked(self) -> Result<Vec<Patch>> {
        if let Some((id, error)) = self.errors.first_key_value() {
            return Err(Error::Invalid(format!("条目 #{id}（{error}）")));
        }
        Ok(self.patches)
    }
}

impl FreezeBook {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn mode(&self, id: u64) -> Option<FreezeMode> {
        self.records.get(&id).map(|(mode, _)| *mode)
    }
    pub fn clear(&mut self) {
        self.records.clear();
    }
    pub fn remove(&mut self, id: u64) {
        self.records.remove(&id);
    }

    /// Manual writes release the selected locks only. Detect other locks
    /// covering the same bits before the caller submits any bytes. This also
    /// catches aliases whose pointers have just moved to the same location.
    pub fn check_manual_write(&self, context: BoundTable<'_>, ids: &BTreeSet<u64>) -> Result<()> {
        if self.records.keys().all(|id| ids.contains(id)) {
            return Ok(());
        }
        let mut selected = context.selected(ids)?;
        for &id in self.records.keys().filter(|id| !ids.contains(id)) {
            selected.push(context.current(id)?);
        }
        let parts = selected
            .into_iter()
            .map(|located| Part {
                id: located.entry.id,
                patch: Patch {
                    address: located.address,
                    bytes: located.field.bytes,
                },
                ty: located.field.ty,
            })
            .collect();
        coalesce(context.image, parts)
            .checked()
            .map_err(|error| Error::Invalid(format!("写入和已有冻结冲突，请先解冻（{error}）")))?;
        Ok(())
    }

    /// Stage a checked all-or-none change of locks. The set is owned by one
    /// desktop document and must be cleared on any source or table replacement.
    pub fn arm(
        &mut self,
        context: BoundTable<'_>,
        ids: &BTreeSet<u64>,
        mode: FreezeMode,
        writable: impl Fn(u64, usize) -> bool,
    ) -> Result<()> {
        if ids.len() > MAX_FREEZES {
            return Err(invalid("同时冻结的条目不能超过 64 个"));
        }
        let mut pending = self.clone();
        let selected = context.capture(ids)?;
        for (id, field) in selected.fields {
            mode.accept(&field, &field)?;
            pending.records.insert(id, (mode, field));
        }
        if pending.len() > MAX_FREEZES {
            return Err(invalid("同时冻结的条目不能超过 64 个"));
        }
        pending.step(context, writable).checked()?;
        *self = pending;
        Ok(())
    }

    /// Evaluate the latest frame. Re-resolve moved pointers and validate the
    /// complete writable range again. A conflict suppresses every overlapping
    /// operation, including a lock whose selected bytes happened to be equal.
    pub fn step(
        &mut self,
        context: BoundTable<'_>,
        writable: impl Fn(u64, usize) -> bool,
    ) -> FreezePlan {
        let mut updates = Vec::new();
        let mut parts = Vec::new();
        let mut errors = BTreeMap::new();
        for (&id, (mode, baseline)) in &self.records {
            let prepare = || -> Result<(Part, Option<FieldValue>)> {
                let Located {
                    entry,
                    address,
                    field: observed,
                } = context.current(id)?;
                if !writable(address, observed.ty.width()) {
                    return Err(invalid("目标范围暂不可写"));
                }
                let advance = mode.accept(baseline, &observed)?;
                let desired = if advance { &observed } else { baseline };
                let part = context.part(entry, address, &observed, desired)?;
                Ok((part, advance.then_some(observed)))
            };
            match prepare() {
                Ok((part, advance)) => {
                    if let Some(value) = advance {
                        updates.push((id, value));
                    }
                    parts.push(part);
                }
                Err(error) => {
                    errors.insert(id, error.to_string());
                }
            }
        }
        let mut plan = coalesce(context.image, parts);
        plan.errors.extend(errors);
        for (id, field) in updates {
            if !plan.errors.contains_key(&id)
                && let Some((_, baseline)) = self.records.get_mut(&id)
            {
                *baseline = field;
            }
        }
        plan
    }
}

struct Part {
    id: u64,
    patch: Patch,
    ty: ValueType,
}

impl Part {
    fn end(&self) -> u128 {
        u128::from(self.patch.address) + self.patch.bytes.len() as u128
    }
}

fn field_mask(ty: ValueType, byte: usize) -> u8 {
    if ty.kind() != Kind::Bits {
        return 0xff;
    }
    let mask = ((1u128 << ty.len()) - 1) << ty.bit_start();
    (mask >> (byte * 8)) as u8
}

/// Sort by absolute address, group physically overlapping writes, and merge
/// disjoint bit fields within each byte. u128 includes a valid end of 2^64.
fn coalesce(image: &Snapshot, mut parts: Vec<Part>) -> FreezePlan {
    parts.sort_by_key(|part| part.patch.address);
    let mut plan = FreezePlan::default();
    let mut start = 0;
    while start < parts.len() {
        let mut stop = start + 1;
        let mut end = parts[start].end();
        while stop < parts.len() && u128::from(parts[stop].patch.address) < end {
            end = end.max(parts[stop].end());
            stop += 1;
        }
        let chunk = &parts[start..stop];
        let address = chunk[0].patch.address;
        let len = (end - u128::from(address)) as usize;
        match merge_chunk(image, address, len, chunk) {
            Ok(Some(patch)) => plan.patches.push(patch),
            Ok(None) => {}
            Err(err) => {
                for part in chunk {
                    plan.errors.insert(part.id, err.to_string());
                }
            }
        }
        start = stop;
    }
    plan
}

fn merge_chunk(
    image: &Snapshot,
    address: u64,
    len: usize,
    chunk: &[Part],
) -> Result<Option<Patch>> {
    let original = image.read(address, len)?;
    let mut bytes = original.to_vec();
    let mut used = vec![0u8; len];
    for part in chunk {
        let offset = (part.patch.address - address) as usize;
        for (i, &value) in part.patch.bytes.iter().enumerate() {
            let mask = field_mask(part.ty, i);
            if used[offset + i] & mask != 0 {
                return Err(Error::Invalid(format!(
                    "写入范围在 {:X} 重叠",
                    address + (offset + i) as u64
                )));
            }
            used[offset + i] |= mask;
            bytes[offset + i] = (bytes[offset + i] & !mask) | (value & mask);
        }
    }
    Ok((original != bytes).then_some(Patch { address, bytes }))
}
