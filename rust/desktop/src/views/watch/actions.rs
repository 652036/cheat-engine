//! UI commands are applied after drawing so every row sees the same snapshot.
use super::*;

impl Studio {
    pub(super) fn record_action(&mut self, ctx: &egui::Context, action: Action) {
        if self.file_job.is_some() && !matches!(action, Action::Dismiss | Action::Release) {
            self.error("文件操作进行中");
            return;
        }
        let mut state = std::mem::take(&mut self.views.table);
        if let Err(error) = state.execute(self, ctx, action) {
            if state.dialog.is_some() {
                state.dialog_error = Some(error.to_string());
            }
            self.error(error);
        }
        self.views.table = state;
    }
}

impl WatchView {
    fn execute(&mut self, app: &mut Studio, ctx: &egui::Context, action: Action) -> Result<()> {
        match action {
            Action::New(parent, group) => {
                let mut entry = EntryDraft::new(parent, app.snapshot().map(Snapshot::base));
                if group {
                    entry.make_group();
                }
                self.show_dialog(Dialog::Entry(entry));
            }
            Action::Edit(id) => {
                let row = find_record(&app.table, id)?;
                self.show_dialog(Dialog::Entry(EntryDraft::edit(
                    row,
                    parent_id(&app.table.entries, id),
                )));
            }
            Action::Settings => {
                self.show_dialog(Dialog::Settings(Settings::from_view(self, &app.table)))
            }
            Action::Delete => {
                self.selected_id()?;
                self.show_dialog(Dialog::Delete);
            }
            Action::Reparent => self.show_dialog(Dialog::Parent(String::new())),
            Action::Relocate => self.show_dialog(Dialog::Offset(String::new(), RecordOffset::Base)),
            Action::Configure(settings) => {
                let mut next = app.table.clone();
                let modules = settings.apply(&mut next)?;
                self.commit(app, next)?;
                if self.pointer_width != settings.pointer_width || self.modules != modules {
                    self.reset_runtime();
                    app.notice("已更新指针与模块设置，并清除冻结、热键授权和暂存值");
                }
                self.pointer_width = settings.pointer_width;
                self.modules = modules;
                self.dismiss();
            }
            Action::Cut => {
                self.execute(app, ctx, Action::Copy)?;
                self.show_dialog(Dialog::Delete);
            }
            Action::Copy => {
                let xml = app.table.copy_records(&self.multi)?.to_xml()?;
                ctx.copy_text(xml.clone());
                self.clipboard = Some(xml);
                app.notice("已复制所选条目及其子项");
            }
            Action::Paste(data) => {
                let xml = data
                    .as_deref()
                    .or(self.clipboard.as_deref())
                    .ok_or_else(|| invalid("请先复制表格条目"))?;
                let import = Table::parse(xml)?;
                if import.table.entries.is_empty() {
                    return Err(invalid("剪贴板没有可粘贴的安全条目"));
                }
                self.show_dialog(Dialog::Paste(import, String::new()));
            }
            Action::Undo => self.travel(app, true)?,
            Action::Redo => self.travel(app, false)?,
            Action::EditValue(id) => {
                let bound = self.context(app)?;
                let address =
                    app.table
                        .resolve(id, bound.image, bound.pointer_width, bound.modules)?;
                let original =
                    app.table
                        .read(id, bound.image, bound.pointer_width, bound.modules)?;
                self.show_dialog(Dialog::Value {
                    id,
                    address,
                    value: original.clone(),
                    original,
                    focus: true,
                });
            }
            Action::ApplyValue(id, address, original, value) => {
                let bound = self.context(app)?;
                let current =
                    app.table
                        .resolve(id, bound.image, bound.pointer_width, bound.modules)?;
                if current != address
                    || original
                        != app
                            .table
                            .read(id, bound.image, bound.pointer_width, bound.modules)?
                {
                    return Err(invalid("当前值或指针位置已变动，请关闭并重新读取"));
                }
                self.write(app, BTreeMap::from([(id, value)]))?;
                self.dismiss();
            }
            Action::Read => {
                let bound = self.context(app)?;
                self.value_input = bound.table.read(
                    self.selected_id()?,
                    bound.image,
                    bound.pointer_width,
                    bound.modules,
                )?;
            }
            Action::Write => {
                if self.multi.len() > MAX_RECORD_BATCH
                    || self.multi.len().saturating_mul(self.value_input.len())
                        > ce_core::MAX_RECORD_BATCH_BYTES
                {
                    return Err(invalid("批量输入超过 4096 项或 8 MiB"));
                }
                let values = self
                    .multi
                    .iter()
                    .map(|id| (*id, self.value_input.clone()))
                    .collect();
                self.write(app, values)?;
            }
            Action::Capture => {
                self.checkpoint = self.context(app)?.capture(&self.multi)?;
                app.notice(format!("已暂存 {} 个条目的原始值", self.checkpoint.len()));
            }
            Action::Restore => {
                if self.checkpoint.is_empty() {
                    return Err(invalid("没有可恢复的暂存值"));
                }
                let patches = self.context(app)?.restore(&self.checkpoint)?;
                self.apply(app, patches, self.checkpoint.ids().collect())?;
            }
            Action::Freeze(ids, mode) => self.arm_freezes(app, &ids, mode)?,
            Action::Thaw(ids) => {
                self.thaw(&ids);
                app.notice(format!("已解冻，剩余 {} 项", self.frozen.len()));
            }
            Action::Release => {
                self.clear_freezes();
                self.armed.clear();
                app.notice("已解除全部冻结和热键授权");
            }
            Action::Hotkeys(id) => self.show_dialog(Dialog::Hotkeys(id)),
            Action::Arm(id, hotkey) => self.authorize(app, id, hotkey)?,
            Action::Disarm(key) => {
                self.armed.remove(&key);
                self.dialog_error = None;
            }
            Action::Trigger(key) => self.trigger(app, key)?,
            Action::Jump => {
                let bound = self.context(app)?;
                let address = bound.table.resolve(
                    self.selected_id()?,
                    bound.image,
                    bound.pointer_width,
                    bound.modules,
                )?;
                bound.image.read(address, 1)?;
                app.open_memory_at(address);
            }
            Action::Import => app.open_file_dialog(FileTask::ImportTable),
            Action::Export => app.open_file_dialog(FileTask::ExportTable),
            Action::Full => app.tab = Tab::Table,
            Action::Hide => {
                self.focused = false;
                app.settings.show_dock = false;
            }
            Action::Dismiss => self.dismiss(),
            edit => self.change_table(app, edit)?,
        }
        Ok(())
    }

    fn dismiss(&mut self) {
        self.dialog = None;
        self.dialog_error = None;
    }

    fn change_table(&mut self, app: &mut Studio, action: Action) -> Result<()> {
        let mut next = app.table.clone();
        let mut added = Vec::new();
        let mut expand = None;
        match action {
            Action::Save(entry, id, parent) => {
                if let Some(id) = id {
                    next.replace_record(id, *entry)?;
                    added.push(id);
                } else {
                    added = next.append_records(parent, vec![*entry])?;
                    next.dropdown(added[0])?;
                }
                expand = parent;
            }
            Action::Remove => next.remove_records(&self.multi)?,
            Action::Reorder(direction) => next.reorder_records(&self.multi, direction)?,
            Action::MoveTo(parent) => {
                next.reparent_records(&self.multi, parent)?;
                expand = parent;
            }
            Action::Offset(delta, part) => next.relocate_records(&self.multi, delta, part)?,
            Action::Hex(hex) | Action::Signed(hex) => {
                for id in &self.multi {
                    let row = next.entry_mut(*id).ok_or_else(|| invalid("原条目已删除"))?;
                    if matches!(action, Action::Signed(_)) {
                        row.value_type = Some(row.signed(hex)?);
                    } else if row
                        .value_type
                        .is_some_and(|ty| ty.kind().is_numeric() || ty.kind() == Kind::Bits)
                    {
                        row.show_hex = hex;
                        if hex {
                            row.show_binary = false;
                        }
                    } else {
                        return Err(invalid("显示进制仅适用于数值和位字段"));
                    }
                }
            }
            Action::Duplicate => {
                added = next.duplicate_records(&self.multi)?;
            }
            Action::Insert(table, parent) => {
                added = next.insert_records(parent, *table)?;
                expand = parent;
            }
            _ => return Err(invalid("无法识别的地址表操作")),
        }
        self.commit(app, next)?;
        self.filter.clear();
        while let Some(id) = expand {
            self.collapsed.remove(&id);
            expand = parent_id(&app.table.entries, id);
        }
        if !added.is_empty() {
            self.select_many(
                added.iter().copied().collect(),
                added.first().copied(),
                true,
            );
        }
        self.dismiss();
        Ok(())
    }

    fn write(&mut self, app: &mut Studio, values: BTreeMap<u64, String>) -> Result<()> {
        let patches = self.context(app)?.edits(&values)?;
        self.apply(app, patches, values.into_keys().collect())
    }

    fn apply(&mut self, app: &mut Studio, patches: Vec<ce_core::Patch>, ids: Ids) -> Result<()> {
        if !app.can_apply_patches()
            || patches
                .iter()
                .any(|patch| !app.can_write_range(patch.address, patch.bytes.len()))
        {
            return Err(invalid("有条目不在允许写入的范围内，已取消整批写入"));
        }
        if patches.is_empty() {
            app.notice("数值未改变");
            return Ok(());
        }
        // The dispatcher temporarily owns this view. Explicitly pass its
        // real lock set and only exempt the IDs we release after success.
        self.frozen
            .check_patches(self.context(app)?, &patches, &ids)?;
        let count = patches.len();
        app.commit_patches(patches)?;
        self.thaw(&ids);
        let prefix = if app.live.is_some() {
            "已提交"
        } else {
            "已写入"
        };
        app.notice(format!("{prefix} {count} 处更改，相关条目已解冻"));
        Ok(())
    }

    fn thaw(&mut self, ids: &Ids) {
        for id in ids {
            self.frozen.remove(*id);
            self.freeze_errors.remove(id);
        }
        if self.frozen.is_empty() {
            self.freeze_report = None;
        }
    }

    fn arm_freezes(&mut self, app: &mut Studio, ids: &Ids, mode: FreezeMode) -> Result<()> {
        let bound = app.table.bind(
            app.snapshot().ok_or_else(|| invalid("请先打开快照"))?,
            self.pointer_width,
            &self.modules,
        );
        self.frozen.arm(bound, ids, mode, |address, len| {
            app.can_write_range(address, len)
        })?;
        app.notice(format!(
            "已启用{}，合计 {} 项",
            mode.label(),
            self.frozen.len()
        ));
        Ok(())
    }

    pub(super) fn toggle(&self, ids: Ids) -> Action {
        if ids.iter().all(|&id| self.frozen.mode(id).is_some()) {
            Action::Thaw(ids)
        } else {
            Action::Freeze(ids, self.freeze_mode)
        }
    }

    fn authorize(&mut self, app: &mut Studio, id: u64, hotkey: RecordHotkey) -> Result<()> {
        let entry = find_record(&app.table, id)?;
        if entry.unresolved_custom() {
            return Err(invalid("请先绑定自定义数值格式再启用热键"));
        }
        if entry.metadata.unresolved_code_page {
            return Err(invalid("请先选择代码页再启用热键"));
        }
        if !entry.metadata.hotkeys.contains(&hotkey) {
            return Err(invalid("热键定义已经改变，请重新授权"));
        }
        let key = hotkey
            .binding()
            .ok_or_else(|| invalid("仅支持已定义的 Ctrl+Alt+字母或数字"))?;
        if let Some((other, _)) = self.armed.get(&key) {
            return Err(invalid(format!(
                "Ctrl+Alt+{key} 已授权给条目 #{other}，请先解除授权"
            )));
        }
        let bound = self.context(app)?;
        let address = app
            .table
            .resolve(id, bound.image, self.pointer_width, &self.modules)?;
        let ty = entry
            .value_type
            .ok_or_else(|| invalid("分组不能启用写入热键"))?;
        if !app.can_write_range(address, ty.width()) {
            return Err(invalid("当前目标未允许写入此范围"));
        }
        self.armed.insert(key, (id, hotkey));
        self.dialog_error = None;
        app.notice(format!("Ctrl+Alt+{key} 已授权，仅在本窗口聚焦时有效"));
        Ok(())
    }

    fn trigger(&mut self, app: &mut Studio, key: char) -> Result<()> {
        let (id, hotkey) = self
            .armed
            .get(&key)
            .cloned()
            .ok_or_else(|| invalid("热键尚未授权"))?;
        let entry = find_record(&app.table, id)?;
        if entry.unresolved_type()
            || !entry.metadata.hotkeys.contains(&hotkey)
            || hotkey.binding() != Some(key)
        {
            self.armed.remove(&key);
            return Err(invalid("条目已变化，必须重新授权"));
        }
        let ids = Ids::from([id]);
        match hotkey.action {
            RecordAction::Set | RecordAction::Increase | RecordAction::Decrease => {
                let value = if hotkey.action == RecordAction::Set {
                    hotkey.value
                } else {
                    let bound = self.context(app)?;
                    let ty = entry.value_type.ok_or_else(|| invalid("分组没有数值"))?;
                    let address =
                        app.table
                            .resolve(id, bound.image, self.pointer_width, &self.modules)?;
                    let raw = bound.image.read(address, ty.width())?;
                    entry.adjusted_value(
                        raw,
                        &hotkey.value,
                        hotkey.action == RecordAction::Increase,
                    )?
                };
                self.write(app, BTreeMap::from([(id, value)]))?;
            }
            RecordAction::Deactivate => self.thaw(&ids),
            RecordAction::Activate => self.arm_freezes(app, &ids, FreezeMode::Exact)?,
            toggle => {
                if self.frozen.mode(id).is_some() {
                    self.thaw(&ids);
                } else {
                    let mode = match toggle {
                        RecordAction::AllowIncrease => FreezeMode::AllowIncrease,
                        RecordAction::AllowDecrease => FreezeMode::AllowDecrease,
                        _ => FreezeMode::Exact,
                    };
                    self.arm_freezes(app, &ids, mode)?;
                }
            }
        }
        Ok(())
    }
}
