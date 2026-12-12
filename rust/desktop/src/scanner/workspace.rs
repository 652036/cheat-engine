//! Translate between UI state and the portable, inert workspace schema.
use super::*;
use ce_core::{WorkspaceAlignment, WorkspaceDraft, WorkspacePage, WorkspaceReference};

pub(super) struct PageStamp {
    revision: u64,
    name: String,
    draft: Draft,
    columns: Columns,
    cursor: usize,
    show_hex: bool,
    interval: u64,
}

impl PageStamp {
    fn of(page: &Page) -> Self {
        Self {
            revision: page.revision,
            name: page.name.clone(),
            draft: page.draft.clone(),
            columns: page.columns,
            cursor: page.cursor,
            show_hex: page.show_hex,
            interval: page.interval,
        }
    }
    pub(super) fn matches(&self, page: &Page) -> bool {
        self.revision == page.revision
            && self.name == page.name
            && self.cursor == page.cursor
            && self.draft == page.draft
            && self.columns == page.columns
            && self.show_hex == page.show_hex
            && self.interval == page.interval
    }
}

impl Draft {
    pub(super) fn portable(&self) -> WorkspaceDraft {
        WorkspaceDraft {
            query: self.query.clone(),
            options: self.options,
            reference: match self.reference {
                Reference::Last => WorkspaceReference::Last,
                Reference::First => WorkspaceReference::First,
                Reference::Compared => WorkspaceReference::Compared,
                Reference::Saved(index) => WorkspaceReference::Saved(index),
            },
            alignment: match self.alignment {
                AlignInput::Any => WorkspaceAlignment::Any,
                AlignInput::Multiple => WorkspaceAlignment::Multiple,
                AlignInput::Suffix => WorkspaceAlignment::Suffix,
            },
            start: self.start.clone(),
            end: self.end.clone(),
            multiple: self.multiple.clone(),
            suffix: self.suffix.clone(),
            ..Default::default()
        }
    }
}

impl Page {
    fn portable(&self) -> WorkspacePage {
        WorkspacePage {
            name: self.name.clone(),
            cursor: self.cursor,
            history: self.history.clone(),
            references: self.saved.clone(),
            draft: WorkspaceDraft {
                show_hex: self.show_hex,
                columns: self.columns,
                interval_ms: self.interval,
                ..self.draft.portable()
            },
        }
    }
    fn from_portable(id: usize, page: WorkspacePage) -> Self {
        let draft = page.draft;
        Self {
            name: page.name,
            cursor: page.cursor,
            history: page.history,
            saved: page.references,
            show_hex: draft.show_hex,
            columns: draft.columns,
            interval: draft.interval_ms,
            draft: Draft {
                query: draft.query,
                options: draft.options,
                reference: match draft.reference {
                    WorkspaceReference::Last => Reference::Last,
                    WorkspaceReference::First => Reference::First,
                    WorkspaceReference::Compared => Reference::Compared,
                    WorkspaceReference::Saved(index) => Reference::Saved(index),
                },
                alignment: match draft.alignment {
                    WorkspaceAlignment::Any => AlignInput::Any,
                    WorkspaceAlignment::Multiple => AlignInput::Multiple,
                    WorkspaceAlignment::Suffix => AlignInput::Suffix,
                },
                start: draft.start,
                end: draft.end,
                multiple: draft.multiple,
                suffix: draft.suffix,
            },
            ..Self::new(id)
        }
    }
}

impl Scanner {
    pub(super) fn workspace_changed(&self) -> bool {
        self.workspace_order
            .as_ref()
            .is_some_and(|ids| ids.iter().copied().ne(self.pages.iter().map(|p| p.id)))
    }
    fn mark_workspace_saved(&mut self) {
        self.workspace_order = Some(self.pages.iter().map(|p| p.id).collect());
        for page in &mut self.pages {
            page.workspace_stamp = Some(PageStamp::of(page));
        }
    }
    pub(super) fn export(&self, image: Snapshot) -> ScanWorkspace {
        ScanWorkspace {
            image,
            pages: self.pages.iter().map(Page::portable).collect(),
            active: self.active,
        }
    }
}

impl Studio {
    pub(crate) fn mark_workspace_saved(&mut self) {
        self.scanner.mark_workspace_saved();
    }

    pub(crate) fn save_scan_workspace(&mut self, path: PathBuf, overwrite: bool) {
        if !self.scans_available() {
            self.error("请先结束当前任务。");
            return;
        }
        let Some(image) = self.snapshot().cloned() else {
            self.error("请先打开快照。");
            return;
        };
        self.scanner.page_mut().auto = None;
        let document = self.scanner.export(image);
        self.save_worker(FileTask::SaveScanWorkspace, path, overwrite, move |path| {
            document.save(path, overwrite)
        });
    }
    pub(crate) fn save_scan_reference(&mut self, path: PathBuf, overwrite: bool) {
        let Some(image) = self.scanner.reference_image().cloned() else {
            self.error("当前没有可另存的参照。");
            return;
        };
        self.save_worker(FileTask::SaveScanReference, path, overwrite, move |path| {
            image.save(path, overwrite)
        });
    }

    pub(crate) fn install_workspace(&mut self, workspace: ScanWorkspace, path: PathBuf) {
        if let Err(error) = workspace.validate() {
            self.error(format!("无效扫描工作区，保留当前数据。{error}"));
            return;
        }
        let ScanWorkspace {
            image,
            pages,
            active,
        } = workspace;
        let count = pages.len();
        let pages = pages
            .into_iter()
            .enumerate()
            .map(|(i, page)| Page::from_portable(i + 1, page))
            .collect();
        self.replace_target(image, Some(path.clone()), false);
        self.active_path = None;
        self.origin_label = Some(format!("工作区 · {}", crate::documents::file_label(&path)));
        self.scanner = Scanner {
            pages,
            active,
            next_id: count + 1,
            ..Scanner::default()
        };
        self.mark_workspace_saved();
        self.tab = Tab::Scan;
        self.remember_file(FileTask::OpenScanWorkspace, &path, 0);
        self.workspace_path = Some(path);
        self.notice(format!("已离线恢复 {count} 个扫描页，自动复扫已关闭。"));
    }
}
