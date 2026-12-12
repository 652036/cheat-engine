//! The main address dock and the full-page manager edit a single document.
//! Runtime state is deliberately separate from imported CT metadata.
mod actions;
mod dialog;
mod entry;
mod history;
mod integration;
mod list;
mod shortcuts;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use ce_core::{
    Address, BoundTable, DropDown, Error, FreezeBook, FreezeMode, Kind, MAX_POINTER_OFFSETS,
    MAX_RECORD_BATCH, MAX_TABLE_CELL_BYTES, ModuleMap, RecordAction, RecordHotkey, RecordMeta,
    RecordMove, RecordOffset, RecordValues, Result, Snapshot, Table, TableEntry, ValueType,
    parse_address, parse_address_offset,
};
use eframe::egui;

use super::{TypeInput, feedback, signed_hex};
use crate::{FileTask, Studio, Tab, theme};
use dialog::{Dialog, Settings};
use entry::EntryDraft;
use history::History;

const ROW_HEIGHT: f32 = 23.0;

type Ids = BTreeSet<u64>;

pub(super) struct WatchView {
    selected: Option<u64>,
    multi: Ids,
    anchor: Option<u64>,
    scroll_to: Option<u64>,
    collapsed: Ids,
    restore_folds: bool,
    filter: String,
    focused: bool,
    pub(super) pointer_width: usize,
    modules: ModuleMap,
    frozen: FreezeBook,
    freeze_errors: BTreeMap<u64, String>,
    freeze_report: Option<String>,
    freeze_mode: FreezeMode,
    armed: BTreeMap<char, (u64, RecordHotkey)>,
    checkpoint: RecordValues,
    clipboard: Option<String>,
    history: History,
    value_input: String,
    dialog: Option<Box<Dialog>>,
    dialog_error: Option<String>,
    confirm_discard: bool,
}

impl Default for WatchView {
    fn default() -> Self {
        Self {
            selected: None,
            multi: Ids::new(),
            anchor: None,
            scroll_to: None,
            collapsed: Ids::new(),
            restore_folds: true,
            filter: String::new(),
            focused: false,
            pointer_width: 8,
            modules: ModuleMap::new(),
            frozen: FreezeBook::default(),
            freeze_errors: BTreeMap::new(),
            freeze_report: None,
            freeze_mode: FreezeMode::Exact,
            armed: BTreeMap::new(),
            checkpoint: RecordValues::default(),
            clipboard: None,
            history: History::default(),
            value_input: String::new(),
            dialog: None,
            dialog_error: None,
            confirm_discard: false,
        }
    }
}

enum Action {
    New(Option<u64>, bool),
    Edit(u64),
    Save(Box<TableEntry>, Option<u64>, Option<u64>),
    Settings,
    Configure(Box<Settings>),
    Delete,
    Remove,
    Reorder(RecordMove),
    Reparent,
    MoveTo(Option<u64>),
    Relocate,
    Offset(i64, RecordOffset),
    Hex(bool),
    Signed(bool),
    Copy,
    Cut,
    Paste(Option<String>),
    Insert(Box<Table>, Option<u64>),
    Duplicate,
    Undo,
    Redo,
    Read,
    EditValue(u64),
    ApplyValue(u64, u64, String, String),
    Write,
    Capture,
    Restore,
    Freeze(Ids, FreezeMode),
    Thaw(Ids),
    Release,
    Hotkeys(u64),
    Arm(u64, RecordHotkey),
    Disarm(char),
    Trigger(char),
    Jump,
    Import,
    Export,
    Full,
    Hide,
    Dismiss,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

impl WatchView {
    pub(super) fn target_changed(&mut self) {
        self.same_layout_changed();
        self.modules.clear();
    }

    pub(super) fn same_layout_changed(&mut self) {
        self.reset_runtime();
        self.dialog = None;
        self.dialog_error = None;
        self.focused = false;
    }

    fn reset_runtime(&mut self) {
        self.clear_freezes();
        self.armed.clear();
        self.checkpoint = RecordValues::default();
        self.value_input.clear();
    }

    pub(super) fn clear_freezes(&mut self) {
        self.frozen.clear();
        self.freeze_errors.clear();
        self.freeze_report = None;
    }

    pub(super) fn table_changed(&mut self) {
        self.reset_runtime();
        self.select_many(Ids::new(), None, false);
        self.filter.clear();
        self.collapsed.clear();
        self.restore_folds = true;
        self.history = History::default();
        self.dialog = None;
        self.dialog_error = None;
        self.focused = false;
    }

    fn select_many(&mut self, ids: Ids, primary: Option<u64>, scroll: bool) {
        self.selected = primary
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first().copied());
        self.multi = ids;
        self.anchor = self.selected;
        self.scroll_to = self.selected.filter(|_| scroll);
        self.value_input.clear();
    }

    fn select(&mut self, id: u64, scroll: bool) {
        self.select_many(Ids::from([id]), Some(id), scroll);
    }

    fn selected_id(&self) -> Result<u64> {
        self.selected.ok_or_else(|| invalid("请先选择条目"))
    }

    fn show_dialog(&mut self, dialog: Dialog) {
        self.confirm_discard = false;
        self.dialog = Some(Box::new(dialog));
        self.dialog_error = None;
    }

    fn context<'a>(&'a self, app: &'a Studio) -> Result<BoundTable<'a>> {
        Ok(app.table.bind(
            app.snapshot()
                .ok_or_else(|| invalid("请先打开快照或连接共享缓冲区"))?,
            self.pointer_width,
            &self.modules,
        ))
    }
}

fn parent_id(entries: &[TableEntry], id: u64) -> Option<u64> {
    for entry in entries {
        if entry.children.iter().any(|child| child.id == id) {
            return Some(entry.id);
        }
        if let Some(parent) = parent_id(&entry.children, id) {
            return Some(parent);
        }
    }
    None
}

fn find_record(table: &Table, id: u64) -> Result<&TableEntry> {
    table
        .entry(id)
        .ok_or_else(|| invalid(format!("找不到条目 #{id}")))
}
