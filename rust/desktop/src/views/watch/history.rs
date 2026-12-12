//! Table history is separate from the image editor. In particular it cannot
//! re-arm a lock, grant a hotkey permission or bring back a saved value.
use super::*;
use std::collections::VecDeque;

const HISTORY_BYTES: usize = 64 * 1024 * 1024;
const HISTORY_STEPS: usize = 32;

struct Revision {
    table: Table,
    selection: Ids,
    current: Option<u64>,
    size: usize,
}

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Revision>,
    redo: VecDeque<Revision>,
}

impl History {
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn push(queue: &mut VecDeque<Revision>, item: Revision) {
        let mut bytes: usize = queue.iter().map(|rev| rev.size).sum();
        while !queue.is_empty()
            && (queue.len() >= HISTORY_STEPS || bytes + item.size > HISTORY_BYTES)
        {
            if let Some(old) = queue.pop_front() {
                bytes -= old.size;
            }
        }
        queue.push_back(item);
    }
}

impl WatchView {
    fn replace(&mut self, app: &mut Studio, table: Table) -> Revision {
        let previous = std::mem::replace(&mut app.table, table);
        let size = previous
            .to_xml()
            .map_or(ce_core::MAX_CT_BYTES, |xml| xml.len())
            + previous.iter().count() * std::mem::size_of::<TableEntry>()
            + self.multi.len() * 32;
        app.mark_table_dirty();
        let reset =
            !self.frozen.is_empty() || !self.armed.is_empty() || !self.checkpoint.is_empty();
        self.reset_runtime();
        if reset {
            app.notice("地址表已修改，已清除冻结、热键授权和暂存值");
        } else {
            app.notice("已更新地址表");
        }
        Revision {
            table: previous,
            selection: self.multi.clone(),
            current: self.selected,
            size,
        }
    }

    pub(super) fn commit(&mut self, app: &mut Studio, next: Table) -> Result<()> {
        if app.file_job.is_some() {
            return Err(invalid("请等文件操作完成"));
        }
        if next != app.table {
            next.to_xml()?;
            let previous = self.replace(app, next);
            History::push(&mut self.history.undo, previous);
            self.history.redo.clear();
            let ids = app.table.iter().map(|r| r.id).collect::<Ids>();
            self.collapsed.retain(|id| ids.contains(id));
            self.multi.retain(|id| ids.contains(id));
            self.select_many(self.multi.clone(), self.selected, true);
        }
        Ok(())
    }

    pub(super) fn travel(&mut self, app: &mut Studio, undo: bool) -> Result<()> {
        let revision = if undo {
            self.history.undo.pop_back()
        } else {
            self.history.redo.pop_back()
        }
        .ok_or_else(|| invalid("没有可撤销或重做的表格操作"))?;
        let current = self.replace(app, revision.table);
        let queue = if undo {
            &mut self.history.redo
        } else {
            &mut self.history.undo
        };
        History::push(queue, current);
        self.filter.clear();
        self.collapsed.clear();
        self.select_many(revision.selection, revision.current, true);
        Ok(())
    }
}
