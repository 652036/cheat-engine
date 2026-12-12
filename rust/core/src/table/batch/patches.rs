//! Preview whole manual writes without copying the image. A patch may move
//! the destination of a frozen pointer and write its new value in one batch.
use super::{BoundTable, FreezeBook, field_mask, invalid};
use crate::{Error, Patch, Result, Snapshot, table::address::PointerSource};
use std::collections::BTreeSet;

impl FreezeBook {
    /// Validate a complete proposed edit, undo or redo without changing the
    /// image, lock state, or history. Only the explicitly edited records may
    /// be released by the caller after a successful submission.
    pub fn check_patches(
        &self,
        context: BoundTable<'_>,
        patches: &[Patch],
        direct: &BTreeSet<u64>,
    ) -> Result<()> {
        if patches.is_empty() || self.records.keys().all(|id| direct.contains(id)) {
            return Ok(());
        }
        let preview = Preview::new(context.image, patches)?;
        for (&id, (_, baseline)) in self.records.iter().filter(|(id, _)| !direct.contains(id)) {
            // Unresolved pointers have no writable destination. A write
            // repairing a pointer must still pass the projected check.
            let locate = |source: &dyn PointerSource| {
                context
                    .table
                    .locate(id, source, context.pointer_width, context.modules)
                    .ok()
                    .map(|(_, address)| address)
            };
            let current = locate(context.image);
            let after = locate(&preview);
            for address in current
                .into_iter()
                .chain(after.filter(|addr| Some(*addr) != current))
            {
                let Ok(field) = context.image.read(address, baseline.ty.width()) else {
                    continue;
                };
                for (offset, bytes) in preview.overlaps(address, field.len()) {
                    let before = &field[offset..offset + bytes.len()];
                    if let Some(index) =
                        before
                            .iter()
                            .zip(bytes)
                            .enumerate()
                            .position(|(i, (old, new))| {
                                (old ^ new) & field_mask(baseline.ty, offset + i) != 0
                            })
                    {
                        return Err(Error::Invalid(format!(
                            "地址 {:X} 与冻结条目 #{id} 冲突，整批未写入。请先解冻该条目",
                            address + (offset + index) as u64
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

struct Preview<'a> {
    image: &'a Snapshot,
    patches: Vec<&'a Patch>,
}

impl<'a> Preview<'a> {
    fn new(image: &'a Snapshot, patches: &'a [Patch]) -> Result<Self> {
        let mut sorted: Vec<_> = patches.iter().collect();
        sorted.sort_unstable_by_key(|patch| patch.address);
        let mut end = 0u128;
        for patch in &sorted {
            if patch.bytes.is_empty() {
                return Err(invalid("补丁至少需要一个字节"));
            }
            image.read(patch.address, patch.bytes.len())?;
            let start = u128::from(patch.address);
            if start < end {
                return Err(invalid("补丁地址范围有重叠"));
            }
            end = start + patch.bytes.len() as u128;
        }
        Ok(Self {
            image,
            patches: sorted,
        })
    }

    // Intersections are offsets relative to the queried field and views into
    // the incoming bytes. u128 includes the exclusive end after u64::MAX.
    fn overlaps(&self, address: u64, len: usize) -> impl Iterator<Item = (usize, &[u8])> {
        let start = u128::from(address);
        let end = start + len as u128;
        let first = self.patches.partition_point(|patch| {
            u128::from(patch.address) + patch.bytes.len() as u128 <= start
        });
        self.patches[first..]
            .iter()
            .take_while(move |patch| u128::from(patch.address) < end)
            .map(move |patch| {
                let base = u128::from(patch.address);
                let lo = start.max(base);
                let hi = end.min(base + patch.bytes.len() as u128);
                (
                    (lo - start) as usize,
                    &patch.bytes[(lo - base) as usize..(hi - base) as usize],
                )
            })
    }
}

impl PointerSource for Preview<'_> {
    fn pointer_bytes(&self, address: u64, width: usize) -> Result<[u8; 8]> {
        let mut bytes = self.image.pointer_bytes(address, width)?;
        for (offset, data) in self.overlaps(address, width) {
            bytes[offset..offset + data.len()].copy_from_slice(data);
        }
        Ok(bytes)
    }
}
