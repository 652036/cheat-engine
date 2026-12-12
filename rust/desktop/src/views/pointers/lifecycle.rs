//! Keep the previous result on screen until a replacement successfully opens.
use super::*;

pub(super) enum Pending {
    Open(PathBuf),
    Import(PointerSet, Vec<PathBuf>),
    Scan {
        image: Snapshot,
        target: u64,
        options: PointerOptions,
        filters: PointerConstraints,
    },
    Tutorial {
        target: u64,
        comparison: Snapshot,
        comparison_target: u64,
    },
    Original,
}

impl Pending {
    fn label(&self) -> &'static str {
        match self {
            Self::Open(_) => "打开指针结果",
            Self::Import(..) => "导入指针结果",
            Self::Scan { .. } => "重新扫描",
            Self::Tutorial { .. } => "打开指针教程",
            Self::Original => "返回原扫描结果",
        }
    }
}

impl Studio {
    pub(crate) fn install_imported_pointers(
        &mut self,
        set: PointerSet,
        sources: Vec<PathBuf>,
    ) -> ce_core::Result<()> {
        if self.live.is_some() || self.has_pointer_modal() {
            return Err(crate::invalid("请先结束当前操作并打开离线快照。"));
        }
        if !self
            .snapshot()
            .is_some_and(|image| image.base() == set.source_base && image.len() == set.source_len)
        {
            return Err(crate::invalid("导入指针结果与当前快照布局不一致。"));
        }
        self.tab = Tab::Pointers;
        self.views
            .pointers
            .replace_with(Pending::Import(set, sources));
        Ok(())
    }

    pub(crate) fn has_pointer_modal(&self) -> bool {
        self.views.pointers.pending.is_some()
    }
    pub(crate) fn has_unsaved_pointers(&self) -> bool {
        let view = &self.views.pointers;
        view.original_dirty || view.dirty || view.job.is_some()
    }
    pub(crate) fn pointer_protected_files(&self) -> Vec<(FileTask, &std::path::Path)> {
        let view = &self.views.pointers;
        let mut files = Vec::new();
        files.extend(
            view.imported_paths
                .iter()
                .map(|path| (FileTask::ImportLegacyPointers, path.as_path())),
        );
        for path in [view.original_path.as_deref(), view.checked_path.as_deref()]
            .into_iter()
            .flatten()
        {
            files.push((FileTask::SavePointers, path));
        }
        if view.comparison_file
            && let Some((path, _)) = &view.comparison
        {
            files.push((FileTask::SaveSnapshot, path.as_path()));
        }
        files
    }

    pub(crate) fn mark_pointer_file_saved(&mut self, path: PathBuf) {
        self.mark_pointers_saved();
        let view = &mut self.views.pointers;
        if view.checked.is_some() {
            // Saving a checked subset over the original's last file also
            // removes the original's on-disk copy.
            if view
                .original_path
                .as_deref()
                .is_some_and(|old| ce_core::same_destination(old, &path).unwrap_or(true))
            {
                view.original_dirty = true;
                view.original_path = None;
            }
            view.checked_path = Some(path);
        } else {
            view.original_path = Some(path);
        }
    }

    pub(crate) fn mark_pointers_saved(&mut self) {
        let view = &mut self.views.pointers;
        if view.checked.is_none() {
            view.original_dirty = false;
        }
        view.dirty = false;
    }
}

impl PointerView {
    pub(in crate::views) fn same_layout_changed(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        self.pending = None;
        self.error = None;
        self.comparison = None;
        self.rebase = false;
        if let Some(set) = self.checked.as_ref().or(self.data.as_ref()) {
            self.comparison_base = format!("{:X}", set.source_base);
            self.comparison_target = format!("{:X}", set.target);
            self.status = Some("快照已切换，保留的路径尚需在当前快照上复核。".into());
        } else {
            self.status = None;
        }
    }

    pub(in crate::views) fn accepts_first_source(&self, image: &Snapshot) -> bool {
        self.checked
            .as_ref()
            .or(self.data.as_ref())
            .is_some_and(|data| data.source_base == image.base() && data.source_len == image.len())
    }

    pub(super) fn replace_with(&mut self, request: Pending) {
        if self.pending.is_some() {
            return;
        }
        let discards_original = !matches!(request, Pending::Original);
        if self.dirty || self.job.is_some() || (discards_original && self.original_dirty) {
            self.pending = Some(request);
        } else {
            self.commit(request);
        }
    }

    pub(super) fn confirmation(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("replace-pointer-results")).show(ctx, |ui| {
            ui.set_width(380.);
            theme::section(ui, "替换当前指针结果？");
            if matches!(pending, Pending::Original) {
                ui.label("返回后将放弃尚未保存的复核结果，原扫描结果会保留。");
            } else if self.checked.is_some() && self.original_dirty {
                ui.label("原扫描结果尚未保存。请先保留需要的复核结果，再点「查看原扫描结果」另存完整路径。继续将替换两组结果。");
            } else {
                ui.label("继续会中止当前任务并替换未保存的结果。要保留这些路径，请先取消并保存当前结果。");
            }
            ui.separator();
            ui.horizontal(|ui| {
                if theme::primary(ui, pending.label()).clicked() {
                    Some(true)
                } else if theme::quiet(ui, "取消").clicked() {
                    Some(false)
                } else {
                    None
                }
            })
            .inner
        });
        if response.inner == Some(true) {
            if let Some(request) = self.pending.take() {
                self.commit(request);
            }
        } else if response.inner == Some(false) || response.should_close() {
            self.pending = None;
        }
    }

    fn commit(&mut self, request: Pending) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        match request {
            Pending::Import(set, sources) => {
                let count = set.results.paths.len();
                self.error = None;
                self.comparison = None;
                self.install(set, false);
                self.imported_paths = sources;
                self.status = Some(format!("已导入 {count} 条路径，可另存为 .ceptr。"));
            }
            Pending::Open(path) => self.start_job("打开指针结果", move |_| {
                PointerSet::load(&path).map(|set| JobOutput::Imported(path, set))
            }),
            Pending::Scan {
                image,
                target,
                options,
                filters,
            } => self.start_job("扫描指针", move |progress| {
                let results = scan_pointers_with(&image, target, &options, &filters, progress)?;
                PointerSet::new(&image, target, options.pointer_width, results)
                    .map(JobOutput::Scanned)
            }),
            Pending::Tutorial {
                target,
                comparison,
                comparison_target,
            } => {
                *self = Self {
                    target: format!("{target:X}"),
                    comparison_target: format!("{comparison_target:X}"),
                    comparison: Some((PathBuf::from("教程：指针迁移快照"), comparison)),
                    ..Self::default()
                };
            }
            Pending::Original => {
                self.checked = None;
                self.checked_path = None;
                self.dirty = self.original_dirty;
                self.status = Some("已返回原扫描结果。".into());
                self.selected = self
                    .data
                    .as_ref()
                    .filter(|data| !data.results.paths.is_empty())
                    .map(|_| 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::{Demo, Result, scan_pointers};
    use std::time::Instant;

    fn settle(app: &mut Studio) {
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.views.pointers.job.is_some() || app.file_job.is_some() {
            assert!(Instant::now() < deadline, "pointer or save task stalled");
            app.views.pointers.poll(&ctx);
            app.poll_file_job();
            thread::yield_now();
        }
        assert!(!app.status.is_error, "{}", app.status.message);
    }

    fn tested_pair() -> Result<(Studio, PointerSet, PointerSet)> {
        let demo = Demo::new()?;
        let mut app = Studio::default();
        app.start_tutorial();
        let image = app.snapshot().unwrap();
        let options = PointerOptions::default();
        let results = scan_pointers(image, Demo::HEALTH, &options, &Progress::default())?;
        let original = PointerSet::new(image, Demo::HEALTH, options.pointer_width, results)?;
        let checked = original.recheck(
            demo.relocated(),
            Demo::RELOCATED_HEALTH,
            false,
            &Progress::default(),
        )?;
        assert!(original.results.paths.len() > checked.results.paths.len());
        Ok((app, original, checked))
    }

    #[test]
    fn saving_rechecked_subset_keeps_original_dirty_until_saved_separately() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let subset = dir.path().join("检查.ceptr");
        let all = dir.path().join("完整.ceptr");
        let (mut app, original, checked) = tested_pair()?;
        let full_count = original.results.paths.len();
        let checked_count = checked.results.paths.len();
        app.views.pointers.install(original, false);
        app.views
            .pointers
            .start_job("复核指针", move |_| Ok(JobOutput::Checked(checked)));
        settle(&mut app);
        app.views.pointers.replace_with(Pending::Original);
        assert!(
            app.has_pointer_modal(),
            "an unsaved subset must be protected"
        );
        app.views.pointers.pending = None;
        app.save_document(FileTask::SavePointers, subset.clone(), false);
        settle(&mut app);
        assert_eq!(
            PointerSet::load(&subset)?.results.paths.len(),
            checked_count
        );
        assert!(!app.views.pointers.dirty);
        assert!(app.has_unsaved_pointers());
        for request in [crate::Confirmation::CloseTarget, crate::Confirmation::Close] {
            app.request_change(request);
            assert!(app.confirmation.take().is_some());
            assert!(app.snapshot().is_some());
        }
        let image = app.snapshot().unwrap().clone();
        for replacement in [
            Pending::Open(subset.clone()),
            Pending::Scan {
                image,
                target: Demo::HEALTH,
                options: PointerOptions::default(),
                filters: PointerConstraints::default(),
            },
        ] {
            app.views.pointers.replace_with(replacement);
            assert!(app.views.pointers.pending.take().is_some());
            assert!(app.views.pointers.job.is_none());
        }
        // Returning to the unsaved original only abandons a saved subset.
        app.views.pointers.replace_with(Pending::Original);
        assert!(!app.has_pointer_modal());
        assert!(app.views.pointers.checked.is_none());
        assert!(app.has_unsaved_pointers());
        app.save_document(FileTask::SavePointers, all.clone(), false);
        settle(&mut app);
        assert!(!app.has_unsaved_pointers());
        assert_eq!(PointerSet::load(&all)?.results.paths.len(), full_count);
        assert_eq!(
            PointerSet::load(&subset)?.results.paths.len(),
            checked_count
        );
        Ok(())
    }

    #[test]
    fn replacing_original_file_with_subset_marks_the_old_result_unsaved_again() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("原始.ceptr");
        let (mut app, original, checked) = tested_pair()?;
        let count = checked.results.paths.len();
        app.views.pointers.install(original, false);
        app.save_document(FileTask::SavePointers, path.clone(), false);
        settle(&mut app);
        assert!(!app.has_unsaved_pointers());
        app.views
            .pointers
            .start_job("复核指针", move |_| Ok(JobOutput::Checked(checked)));
        settle(&mut app);
        app.save_document(FileTask::SavePointers, path.clone(), true);
        settle(&mut app);
        assert_eq!(PointerSet::load(&path)?.results.paths.len(), count);
        assert!(app.has_unsaved_pointers());
        assert!(app.views.pointers.original_dirty);
        assert!(!app.views.pointers.dirty);
        Ok(())
    }
}
