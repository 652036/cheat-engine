use super::*;
use ce_core::SearchHit;

impl Studio {
    pub(crate) fn script_table_settings(&self) -> (usize, ModuleMap) {
        let state = &self.views.table;
        (state.pointer_width, state.modules.clone())
    }

    pub(crate) fn append_structure_layouts(
        &mut self,
        layouts: Vec<ce_core::StructureLayout>,
    ) -> Result<()> {
        if self.file_job.is_some() || self.has_record_modal() {
            return Err(invalid("请先完成地址表或文件操作"));
        }
        ce_core::StructureLayout::validate_set(&layouts)?;
        let mut next = self.table.clone();
        let mut names = std::collections::BTreeSet::new();
        for layout in layouts {
            let name = layout.name.trim().to_lowercase();
            if name.is_empty() || !names.insert(name.clone()) {
                return Err(invalid("待追加的结构名称为空或重复，地址表未变更"));
            }
            let mut matches = next
                .structures
                .iter()
                .filter(|item| item.name.trim().to_lowercase() == name);
            if let Some(existing) = matches.next() {
                if existing != &layout || matches.next().is_some() {
                    return Err(invalid("地址表中存在冲突的同名结构，未追加任何结构"));
                }
            } else {
                next.structures.push(layout);
            }
        }
        if next.structures.len() == self.table.structures.len() {
            return Err(invalid("所有结构都已存在，地址表未变更"));
        }
        let mut state = std::mem::take(&mut self.views.table);
        let result = state.commit(self, next);
        self.views.table = state;
        result
    }

    pub(crate) fn can_export_table(&self) -> bool {
        self.table_dirty || !self.table.is_empty()
    }

    pub(crate) fn new_record(&mut self) {
        if !self.has_record_modal() && self.file_job.is_none() {
            self.tab = Tab::Table;
            self.views.table.show_dialog(Dialog::Entry(EntryDraft::new(
                None,
                self.snapshot().map(Snapshot::base),
            )));
        }
    }

    pub(crate) fn has_record_modal(&self) -> bool {
        self.views.table.dialog.is_some()
    }

    pub(crate) fn has_record_draft(&self) -> bool {
        self.views.table.has_draft(self)
    }

    pub(crate) fn release_all_freezes(&mut self) {
        self.views.table.clear_freezes();
        self.views.table.armed.clear();
    }

    pub(crate) fn check_frozen_patches(&self, patches: &[ce_core::Patch]) -> Result<()> {
        let state = &self.views.table;
        if state.frozen.is_empty() {
            return Ok(());
        }
        state
            .frozen
            .check_patches(state.context(self)?, patches, &Ids::new())
    }

    pub(crate) fn has_table_freezes(&self) -> bool {
        !self.views.table.frozen.is_empty()
    }

    pub(crate) fn table_view(&mut self, ui: &mut egui::Ui) {
        self.record_panel(ui, false);
    }

    pub(crate) fn table_dock(&mut self, ui: &mut egui::Ui) {
        self.record_panel(ui, true);
    }

    fn record_panel(&mut self, ui: &mut egui::Ui, dock: bool) {
        let mut state = std::mem::take(&mut self.views.table);
        if state.restore_folds {
            state.collapsed = self
                .table
                .iter()
                .filter(|r| {
                    r.metadata.options.hide_children || r.metadata.options.always_hide_children
                })
                .map(|r| r.id)
                .collect();
            state.restore_folds = false;
        }
        let action = ui
            .add_enabled_ui(self.file_job.is_none(), |ui| state.panel(ui, self, dock))
            .inner;
        let action = if state.dialog.is_some() {
            state.dialog_ui(ui.ctx(), self)
        } else {
            action
        };
        self.views.table = state;
        if let Some(action) = action {
            self.record_action(ui.ctx(), action);
        }
    }

    #[cfg(test)]
    pub(crate) fn add_scan_entry(&mut self, address: u64, ty: ValueType, hex: bool) {
        match self.add_scan_hits(&[SearchHit { address, ty }], hex) {
            Ok(_) => self.notice("已添加到地址表"),
            Err(error) => self.error(error),
        }
    }

    pub(crate) fn add_inspected_value(&mut self, address: u64, ty: ValueType, description: String) {
        self.add_one_watch(description, Address::absolute(address), ty);
    }

    pub(crate) fn add_pointer_entry(&mut self, address: Address, ty: ValueType) {
        self.add_one_watch(format!("指针 · {} 层", address.offsets.len()), address, ty);
    }

    fn add_one_watch(&mut self, description: String, address: Address, ty: ValueType) {
        let record = TableEntry {
            description,
            address: Some(address),
            value_type: Some(ty),
            ..Default::default()
        };
        match self.append_watch(vec![record]) {
            Ok(_) => self.notice("已添加到地址表"),
            Err(error) => self.error(error),
        }
    }

    pub(crate) fn add_scan_hits(&mut self, hits: &[SearchHit], hex: bool) -> Result<usize> {
        if hits.is_empty() || hits.len() > MAX_RECORD_BATCH {
            return Err(invalid("每次可添加 1 到 4096 条扫描结果"));
        }
        let mut batch = Vec::with_capacity(hits.len());
        for hit in hits {
            if hit.ty.width() > MAX_TABLE_CELL_BYTES {
                return Err(invalid("单个地址表数值超出 64 KiB 上限"));
            }
            let ty = if hit.ty.kind() == Kind::Group {
                ValueType::new(Kind::Bytes, hit.ty.width())?
            } else {
                hit.ty
            };
            batch.push(TableEntry {
                description: format!("地址 {:X}", hit.address),
                address: Some(Address::absolute(hit.address)),
                value_type: Some(ty),
                show_hex: hex && (ty.kind().is_numeric() || ty.kind() == Kind::Bits),
                ..Default::default()
            });
        }
        self.append_watch(batch)?;
        Ok(hits.len())
    }

    fn append_watch(&mut self, entries: Vec<TableEntry>) -> Result<()> {
        if self.file_job.is_some() || self.has_record_modal() {
            return Err(invalid("请先完成地址表或文件操作"));
        }
        let mut next = self.table.clone();
        let ids = next.append_records(None, entries)?;
        let mut state = std::mem::take(&mut self.views.table);
        let result = state.commit(self, next);
        if result.is_ok() {
            self.settings.show_dock = true;
            state.filter.clear();
            state.select_many(ids.iter().copied().collect(), ids.first().copied(), true);
        }
        self.views.table = state;
        result
    }

    pub(crate) fn refresh_table_freezes(&mut self) {
        if !self.can_refresh_table_freezes() || !self.has_table_freezes() {
            return;
        }
        let mut state = std::mem::take(&mut self.views.table);
        let result = state.tick(self);
        state.freeze_report = result.err().map(|error| format!("冻结写入失败　{error}"));
        self.views.table = state;
    }
}

impl WatchView {
    fn tick(&mut self, app: &mut Studio) -> Result<()> {
        let image = app.snapshot().ok_or_else(|| invalid("数据源已关闭"))?;
        let bound = app.table.bind(image, self.pointer_width, &self.modules);
        let plan = self.frozen.step(bound, |address, length| {
            app.can_write_range(address, length)
        });
        self.freeze_errors = plan.errors;
        if !plan.patches.is_empty() {
            // The freeze planner has already checked permissions, pointer
            // locations and conflicts between all participating records.
            app.commit_patches(plan.patches)?;
        }
        Ok(())
    }
}
