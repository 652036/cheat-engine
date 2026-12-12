use super::*;

const MAX_HISTORY: usize = 16;
const HISTORY_BYTES: usize = 768 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reference {
    #[default]
    Last,
    First,
    Compared,
    Saved(usize),
}

impl Reference {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Last => "上次扫描",
            Self::First => "首次扫描",
            Self::Compared => "本轮比较基准",
            Self::Saved(_) => "已保存参照",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AlignInput {
    #[default]
    Any,
    Multiple,
    Suffix,
}

impl AlignInput {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Any => "任意字节",
            Self::Multiple => "按倍数对齐",
            Self::Suffix => "地址后缀",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Draft {
    pub(super) options: SearchOptions,
    pub(super) query: Query,
    pub(super) reference: Reference,
    pub(super) start: String,
    pub(super) end: String,
    pub(super) alignment: AlignInput,
    pub(super) multiple: String,
    pub(super) suffix: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            query: Query::default(),
            options: SearchOptions::default(),
            reference: Reference::Last,
            start: String::new(),
            end: String::new(),
            alignment: AlignInput::Any,
            multiple: "4".to_owned(),
            suffix: String::new(),
        }
    }
}

pub(super) use ce_core::{
    NamedSnapshot as Named, WorkspaceColumns as Columns, WorkspaceRound as ScanRecord,
};
const MAX_PAGES: usize = ce_core::MAX_WORKSPACE_PAGES;
const MAX_REFERENCES: usize = ce_core::MAX_WORKSPACE_REFERENCES;
const TOTAL_BYTES: usize = 2 * 1024 * 1024 * 1024;

pub(super) struct Page {
    pub(super) id: usize,
    pub(super) name: String,
    pub(super) initial_name: String,
    pub(super) draft: Draft,
    pub(super) initial_draft: Draft,
    pub(super) history: Vec<ScanRecord>,
    pub(super) cursor: usize,
    pub(super) saved: Vec<Named>,
    pub(super) saved_cursor: Option<usize>,
    pub(super) session_path: Option<PathBuf>,
    pub(super) imported_paths: Vec<PathBuf>,
    pub(super) sources: Vec<sources::Source>,
    pub(super) workspace_stamp: Option<workspace::PageStamp>,
    pub(super) revision: u64,
    pub(super) selection: ResultRows,
    pub(super) anchor: Option<usize>,
    pub(super) last_click: Option<(usize, f64)>,
    pub(super) focus: Option<usize>,
    pub(super) first_row: Option<usize>,
    pub(super) block: usize,
    pub(super) show_hex: bool,
    pub(super) columns: Columns,
    pub(super) auto: Option<Instant>,
    pub(super) interval: u64,
}

impl Page {
    pub(super) fn new(id: usize) -> Self {
        Self {
            id,
            name: format!("扫描 {id}"),
            initial_name: format!("扫描 {id}"),
            draft: Draft::default(),
            initial_draft: Draft::default(),
            history: vec![],
            cursor: 0,
            saved: vec![],
            saved_cursor: None,
            session_path: None,
            imported_paths: Vec::new(),
            sources: Vec::new(),
            workspace_stamp: None,
            revision: 0,
            selection: ResultRows::default(),
            anchor: None,
            last_click: None,
            focus: None,
            first_row: None,
            block: 0,
            show_hex: false,
            columns: Columns::default(),
            auto: None,
            interval: 1000,
        }
    }

    pub(super) fn current(&self) -> Option<&ScanRecord> {
        self.history.get(self.cursor)
    }
    pub(super) fn result(&self) -> Option<&Search> {
        self.current().map(|record| &record.results)
    }
    /// A named comparison can differ from the chronological previous round.
    /// A resumed 0.1 session retains only the actual comparison image.
    pub(super) fn previous_round(&self) -> Option<&Snapshot> {
        let result = self.result()?;
        self.history[..self.cursor]
            .iter()
            .rev()
            .find(|record| record.results.round() < result.round())
            .map(|record| record.results.image())
    }

    pub(super) fn reference_image(&self) -> Option<&Snapshot> {
        match self.draft.reference {
            Reference::Last => self.result().map(Search::image),
            Reference::First => self.result().map(Search::first_image),
            Reference::Compared => self.result().map(Search::previous_image),
            Reference::Saved(index) => self.saved.get(index).map(|item| &item.image),
        }
    }
    pub(super) fn has_unsaved(&self) -> bool {
        if let Some(stamp) = &self.workspace_stamp {
            return !stamp.matches(self);
        }
        // A .cescan only contains the selected round. Its successful write
        // cannot mark additional history, references or changed criteria clean.
        !self.saved.is_empty()
            || self.history.len() > 1
            || self.name != self.initial_name
            || self.draft != self.initial_draft
            || (!self.history.is_empty() && self.saved_cursor != Some(self.cursor))
    }
    pub(super) fn clear_selection(&mut self) {
        self.selection.clear();
        self.anchor = None;
        self.last_click = None;
        self.focus = None;
        self.first_row = Some(0);
        self.block = 0;
    }
    pub(super) fn reset(&mut self) {
        self.revision += 1;
        self.clear_selection();
        self.history.clear();
        self.cursor = 0;
        self.saved_cursor = None;
        self.session_path = None;
        self.imported_paths.clear();
        self.prune_sources();
        self.draft.reference = Reference::Last;
        self.draft.query.mode = Mode::Exact;
        self.draft.options.inverse = false;
        self.initial_draft.clone_from(&self.draft);
        self.auto = None;
    }
    pub(super) fn set_cursor(&mut self, cursor: usize) {
        if cursor >= self.history.len() {
            return;
        }
        self.cursor = cursor;
        self.clear_selection();
        let record = &self.history[cursor];
        let family = record.results.family();
        self.show_hex = record.show_hex;
        self.draft.query.all_numeric = family == SearchFamily::Numeric;
        self.draft.options.any_bit = family == SearchFamily::BitOffsets;
        self.draft.options.both_strings = family == SearchFamily::TextEncodings;
        self.draft.query.kind = match family {
            SearchFamily::Single(kind) => kind,
            SearchFamily::Numeric => Kind::U32,
            SearchFamily::BitOffsets => Kind::Bits,
            SearchFamily::TextEncodings => Kind::Utf8,
        };
        if let Some(ty) = record.results.single_type() {
            self.draft.query.bit_start = ty.bit_start();
        }
        if !valid_mode(self.draft.query.kind, self.draft.query.mode, true) {
            self.draft.query.mode = Mode::Exact;
        }
    }
    pub(super) fn insert(&mut self, record: ScanRecord) {
        self.revision += 1;
        let mixed = record.results.single_type().is_none();
        self.history.truncate(self.cursor.saturating_add(1));
        self.saved_cursor = self
            .saved_cursor
            .filter(|&index| index < self.history.len());
        if self.history.is_empty() {
            self.columns.ty = mixed;
        }
        self.history.push(record);
        while self.history.len() > 1
            && (self.history.len() > MAX_HISTORY || self.history_size() > HISTORY_BYTES)
        {
            self.discard_first();
        }
        self.set_cursor(self.history.len() - 1);
        self.prune_sources();
        if self.history.len() == 1 {
            self.initial_draft.clone_from(&self.draft);
        }
    }
    pub(super) fn discard_first(&mut self) {
        self.history.remove(0);
        self.prune_sources();
        self.saved_cursor = self.saved_cursor.and_then(|index| index.checked_sub(1));
        self.cursor = self.cursor.saturating_sub(1);
    }
    pub(super) fn history_size(&self) -> usize {
        let mut seen = HashSet::new();
        memory_cost(
            self.saved.iter().map(|item| &item.image),
            self.history.iter(),
            &mut seen,
        )
    }
    pub(super) fn select(&mut self, index: usize, extend: bool, toggle: bool) {
        if extend {
            if !toggle {
                self.selection.clear();
            }
            let start = self.anchor.unwrap_or(index);
            self.selection.add(start.min(index)..start.max(index) + 1);
        } else {
            if toggle {
                self.selection.toggle(index);
            } else {
                self.selection = ResultRows::from(index..index + 1);
            }
            self.anchor = Some(index);
        }
        self.focus = Some(index);
    }
}

fn memory_cost<'a>(
    images: impl Iterator<Item = &'a Snapshot>,
    history: impl Iterator<Item = &'a ScanRecord>,
    seen: &mut HashSet<*const u8>,
) -> usize {
    let mut cost = 0usize;
    let mut remember = |image: &Snapshot| {
        if seen.insert(image.bytes().as_ptr()) {
            image.len()
        } else {
            0
        }
    };
    for item in images {
        cost = cost.saturating_add(remember(item));
    }
    for record in history {
        cost = cost.saturating_add(record.results.candidate_bytes());
        for image in [
            record.results.image(),
            record.results.first_image(),
            record.results.previous_image(),
        ] {
            cost = cost.saturating_add(remember(image));
        }
    }
    cost
}

pub(crate) struct Scanner {
    pub(super) pages: Vec<Page>,
    pub(super) active: usize,
    pub(super) tab_click: Option<(usize, f64)>,
    pub(super) next_id: usize,
    pub(super) workspace_order: Option<Vec<usize>>,
    pub(super) job: Option<jobs::Job>,
    pub(super) modal: Option<dialogs::Dialog>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self {
            pages: vec![Page::new(1)],
            active: 0,
            tab_click: None,
            next_id: 2,
            workspace_order: None,
            job: None,
            modal: None,
        }
    }
}

impl Scanner {
    pub(super) fn page(&self) -> &Page {
        &self.pages[self.active]
    }
    pub(super) fn page_mut(&mut self) -> &mut Page {
        &mut self.pages[self.active]
    }
    pub(crate) fn result(&self) -> Option<&Search> {
        self.page().result()
    }
    pub(crate) fn reference_image(&self) -> Option<&Snapshot> {
        self.page().reference_image()
    }
    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }
    pub(crate) fn clear(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.cancel();
        }
        *self = Self::default();
    }
    pub(crate) fn mark_saved(&mut self) {
        self.page_mut().saved_cursor = Some(self.page().cursor);
    }
    pub(crate) fn resume(&mut self, results: Search) {
        self.clear();
        self.page_mut().draft.query.mode = Mode::Refresh;
        self.page_mut().insert(ScanRecord {
            results,
            mode: None,
            duration: None,
            show_hex: false,
        });
        self.mark_saved();
    }
    pub(crate) fn matches_layout(&self, image: &Snapshot) -> bool {
        self.result().is_some()
            && self.pages.iter().all(|page| {
                page.result()
                    .is_none_or(|search| search.image().same_layout(image))
                    && page.saved.iter().all(|item| item.image.same_layout(image))
            })
    }
    pub(super) fn import_numeric(&mut self, results: Search) -> Result<()> {
        let ty = results
            .single_type()
            .filter(|ty| ty.kind().is_numeric())
            .ok_or_else(|| invalid("只可导入单一数值类型的扫描结果。"))?;
        let record = ScanRecord {
            results,
            mode: None,
            duration: None,
            show_hex: false,
        };
        if self.cost(false, Some(&record), None) > TOTAL_BYTES {
            return Err(invalid("导入后扫描页总内存将超过 2 GiB。"));
        }
        self.new_tab()?;
        let page = self.page_mut();
        page.name = format!("导入扫描 {}", page.id);
        page.initial_name.clone_from(&page.name);
        page.draft.query.kind = ty.kind();
        page.draft.query.mode = Mode::Refresh;
        page.insert(record);
        Ok(())
    }
    pub(crate) fn tutorial_setup(&mut self, kind: Kind, mode: Mode, value: &str) -> Result<()> {
        if self.running() || self.modal.is_some() {
            return Err(invalid("请先结束当前扫描任务。"));
        }
        if self.page().has_unsaved() {
            self.new_tab()?;
        } else {
            let id = self.page().id;
            self.pages[self.active] = Page::new(id);
        }
        let draft = &mut self.page_mut().draft;
        draft.query.kind = kind;
        draft.query.mode = mode;
        draft.query.value = value.to_owned();
        if kind.is_numeric() {
            draft.alignment = AlignInput::Multiple;
        }
        let page = self.page_mut();
        page.initial_draft.clone_from(&page.draft);
        Ok(())
    }
    pub(crate) fn tutorial_refine(&mut self, mode: Mode) {
        if self.result().is_some() {
            self.page_mut().draft.query.mode = mode;
        }
    }

    pub(super) fn switch_tab(&mut self, index: usize) {
        if index < self.pages.len() && !self.running() && self.modal.is_none() {
            self.page_mut().auto = None;
            self.active = index;
        }
    }
    pub(super) fn new_tab(&mut self) -> Result<()> {
        if self.pages.len() >= MAX_PAGES {
            return Err(invalid("最多同时打开 12 个扫描页。"));
        }
        while self
            .pages
            .iter()
            .any(|page| page.name == format!("扫描 {}", self.next_id))
        {
            self.next_id += 1;
        }
        self.pages.push(Page::new(self.next_id));
        self.next_id += 1;
        self.switch_tab(self.pages.len() - 1);
        Ok(())
    }
    pub(super) fn close_tab(&mut self) {
        self.pages.remove(self.active);
        if self.pages.is_empty() {
            self.pages.push(Page::new(self.next_id));
            self.next_id += 1;
        }
        self.active = self.active.min(self.pages.len() - 1);
    }
    pub(super) fn cost(
        &self,
        skip_current_history: bool,
        extra: Option<&ScanRecord>,
        named: Option<&Snapshot>,
    ) -> usize {
        let mut seen = HashSet::new();
        let mut total = memory_cost(named.into_iter(), extra.into_iter(), &mut seen);
        for (index, page) in self.pages.iter().enumerate() {
            let count = if skip_current_history && self.active == index {
                0
            } else {
                page.history.len()
            };
            let used = memory_cost(
                page.saved.iter().map(|item| &item.image),
                page.history.iter().take(count),
                &mut seen,
            );
            total = total.saturating_add(used);
        }
        total
    }
    pub(super) fn store(&mut self, record: ScanRecord) -> Result<()> {
        if self.cost(true, Some(&record), None) > TOTAL_BYTES {
            return Err(invalid(
                "扫描页总内存将超过 2 GiB，请关闭其他页或删除参照后重试。",
            ));
        }
        self.page_mut().insert(record);
        while self.page().history.len() > 1 && self.cost(false, None, None) > TOTAL_BYTES {
            self.page_mut().discard_first();
        }
        Ok(())
    }
    pub(super) fn remember(&mut self, name: &str, image: Snapshot) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 48 || name.chars().any(char::is_control) {
            return Err(invalid("参照名应为 1 到 48 个可打印字符。"));
        }
        if self.page().saved.len() >= MAX_REFERENCES {
            return Err(invalid("每页最多保存 16 个参照。"));
        }
        if self.page().saved.iter().any(|item| item.name == name) {
            return Err(invalid("本页已有同名参照。"));
        }
        if self
            .result()
            .is_some_and(|scan| !scan.image().same_layout(&image))
        {
            return Err(invalid("参照的起始地址或长度与扫描数据不一致。"));
        }
        if self.cost(false, None, Some(&image)) > TOTAL_BYTES {
            return Err(invalid("保存后扫描页总内存将超过 2 GiB。"));
        }
        let page = self.page_mut();
        page.draft.reference = Reference::Saved(page.saved.len());
        page.revision += 1;
        page.saved.push(Named {
            name: name.to_owned(),
            image,
        });
        page.columns.reference = true;
        Ok(())
    }
}
