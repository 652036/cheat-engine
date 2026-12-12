//! Command-line access to the same portable document used by the desktop.
use super::*;
use ce_core::{
    MAX_WORKSPACE_PAGES, MAX_WORKSPACE_ROUNDS, ScanWorkspace, WorkspaceAlignment, WorkspacePage,
    WorkspaceReference, WorkspaceRound,
};

#[derive(Args)]
pub(super) struct WorkspaceArgs {
    /// 从现有 .cework 工作区选择扫描页继续
    #[arg(long,conflicts_with_all=["input","base","resume","dump_region"])]
    pub(super) workspace: Option<PathBuf>,
    /// 工作区页号，从 1 开始。默认使用已保存的活动页
    #[arg(long, requires = "workspace", conflicts_with = "new_page")]
    page: Option<usize>,
    /// 使用工作区当前快照开始一个独立扫描页
    #[arg(long,requires_all=["workspace","save_workspace"])]
    new_page: Option<String>,
    /// 切换到指定的历史项，编号从 1 开始
    #[arg(long, requires = "workspace", conflicts_with = "new_page")]
    history: Option<usize>,
    /// 在工作区当前快照上执行一次已保存的扫描条件，等同桌面 F5
    #[arg(long,requires="workspace",conflicts_with_all=[
        "new_page", "list_pages", "next", "kind", "value", "value2", "mode", "start", "end",
        "align", "suffix", "len", "bit_start", "hex", "float_mode", "ignore_case",
        "inverse", "any_bit", "decimal_bits", "both_strings"
    ])]
    run_draft: bool,
    /// 仅列出工作区各页、历史游标和命名参照
    #[arg(long,requires="workspace",conflicts_with_all=["new_page","next","save_workspace","save_session","save_reference","out","export_csv"])]
    pub(super) list_pages: bool,
    /// 另存 .cework。内嵌当前、历史和比较快照的原始字节
    #[arg(long)]
    pub(super) save_workspace: Option<PathBuf>,
    /// 明确允许替换指定工作区文件
    #[arg(long, requires = "save_workspace")]
    pub(super) overwrite_workspace: bool,
    /// 另存一份比较快照的原始字节，不覆盖已有文件
    #[arg(long)]
    pub(super) save_reference: Option<PathBuf>,
    /// 另存时选择的参照，如 @名称、first、previous、compared、last
    #[arg(long, requires = "save_reference")]
    pub(super) export_reference: Option<PathBuf>,
}

pub(super) struct Document(Option<ScanWorkspace>);

impl Document {
    pub(super) fn open(args: &ScanArgs) -> Result<Self> {
        let opts = &args.advanced.documents;
        let Some(path) = &opts.workspace else {
            return Ok(Self(None));
        };
        let mut doc = ScanWorkspace::load(path)
            .with_context(|| format!("打开扫描工作区 {}", path.display()))?;
        if let Some(page) = opts.page {
            ensure!((1..=doc.pages.len()).contains(&page), "工作区页号超出范围");
            doc.active = page - 1;
        }
        if let Some(index) = opts.history {
            let page = &mut doc.pages[doc.active];
            ensure!(
                (1..=page.history.len()).contains(&index),
                "工作区历史编号超出范围"
            );
            page.cursor = index - 1;
        }
        if let Some(name) = &opts.new_page {
            ensure!(doc.pages.len() < MAX_WORKSPACE_PAGES, "工作区已满");
            let page = WorkspacePage {
                name: name.trim().into(),
                ..Default::default()
            };
            page.validate(&doc.image)?;
            doc.active = doc.pages.len();
            doc.pages.push(page);
        }
        Ok(Self(Some(doc)))
    }

    pub(super) fn current(&self) -> Option<&Snapshot> {
        self.0.as_ref().map(|doc| &doc.image)
    }
    fn page(&self) -> Option<&WorkspacePage> {
        self.0.as_ref().map(|doc| &doc.pages[doc.active])
    }

    pub(super) fn reference(&self) -> PathBuf {
        let Some(page) = self.page() else {
            return "last".into();
        };
        match page.draft.reference {
            WorkspaceReference::First => "first".into(),
            WorkspaceReference::Last => "last".into(),
            WorkspaceReference::Compared => "compared".into(),
            WorkspaceReference::Saved(index) => format!("@{}", page.references[index].name).into(),
        }
    }

    fn run_draft(&mut self, refs: &mut References<'_>) -> Result<Search> {
        let doc = self.0.as_mut().context("缺少工作区")?;
        let page = &mut doc.pages[doc.active];
        let result = page
            .run_draft(&doc.image, &Progress::default())
            .context("执行工作区扫描条件")?;
        refs.saved = page.references.clone();
        refs.previous = page.result().map(|search| search.image().clone());
        let query = &page.draft.query;
        let mode = query.mode;
        let show_hex = if page.history.is_empty() {
            query.hex && (query.kind.is_int() || query.all_numeric)
        } else {
            page.draft.show_hex
        };
        set_kind(page, &result);
        append(page, &result, Some(mode), show_hex);
        doc.validate()?;
        Ok(result)
    }

    pub(super) fn begin<'a>(
        &mut self,
        args: &'a ScanArgs,
        query: &mut Query,
        options: &mut SearchOptions,
        refs: &mut References<'_>,
    ) -> Result<(Search, &'a Path)> {
        let opts = &args.advanced.documents;
        if opts.run_draft {
            let search = self.run_draft(refs)?;
            return Ok((search, opts.workspace.as_deref().context("缺少工作区路径")?));
        }
        if let Some(page) = self.page() {
            refs.saved = page.references.clone();
            if let Some(result) = page.result() {
                ensure!(
                    args.kind.is_none()
                        && args.value.is_none()
                        && args.value2.is_none()
                        && args.start.is_none()
                        && args.end.is_none()
                        && args.align.is_none()
                        && args.suffix.is_none()
                        && args.formatting.len.is_none()
                        && args.formatting.bit_start == 0
                        && !options.inverse
                        && !options.any_bit
                        && !options.both_strings
                        && matches!(args.mode, ScanMode::Exact),
                    "继续已有工作区扫描时请用 --next，另起扫描请用 --new-page"
                );
                refs.previous = page.history[..page.cursor]
                    .iter()
                    .rev()
                    .find(|r| r.results.round() < result.round())
                    .map(|r| r.results.image().clone());
                query.kind = page.draft.query.kind;
                query.all_numeric = result.is_all();
                query.bit_start = page.draft.query.bit_start;
                query.value_len = page.draft.query.value_len;
                query.case_sensitive = page.draft.query.case_sensitive && !args.ignore_case;
                options.any_bit = page.draft.options.any_bit;
                options.both_strings = page.draft.options.both_strings;
                return Ok((
                    result.clone(),
                    opts.workspace.as_deref().context("缺少工作区路径")?,
                ));
            }
        }
        let (search, path) = if let Some(image) = self.current() {
            (
                args.first_in(image, query, options)?,
                opts.workspace.as_deref().context("缺少工作区路径")?,
            )
        } else {
            args.initial(query, options)?
        };
        if opts.save_workspace.is_some() || self.0.is_some() {
            let doc = self.0.get_or_insert_with(|| ScanWorkspace {
                image: search.image().clone(),
                active: 0,
                pages: vec![WorkspacePage {
                    name: "扫描 1".into(),
                    ..Default::default()
                }],
            });
            let page = &mut doc.pages[doc.active];
            page.draft.query = query.clone();
            page.draft.options = *options;
            page.draft.start = args.start.map(|n| format!("{n:X}")).unwrap_or_default();
            page.draft.end = args.end.map(|n| format!("{n:X}")).unwrap_or_default();
            if let Some(step) = args.align {
                page.draft.alignment = WorkspaceAlignment::Multiple;
                page.draft.multiple = step.to_string();
            }
            if let Some(suffix) = &args.suffix {
                page.draft.alignment = WorkspaceAlignment::Suffix;
                page.draft.suffix = suffix.clone();
            }
            if args.resume.is_some() {
                page.draft.query.mode = Mode::Refresh;
            }
            page.draft.columns.ty = search.single_type().is_none();
            set_kind(page, &search);
            append(
                page,
                &search,
                args.resume.is_none().then_some(query.mode),
                query.hex,
            );
            doc.validate()?;
        }
        Ok((search, path))
    }

    pub(super) fn record(
        &mut self,
        search: &Search,
        query: &Query,
        options: SearchOptions,
        choice: &Path,
        refs: &References<'_>,
    ) -> Result<()> {
        if let Some(doc) = &mut self.0 {
            doc.image = search.image().clone();
            let page = &mut doc.pages[doc.active];
            page.draft.query = query.clone();
            page.draft.options = options;
            page.references = refs.saved.clone();
            page.draft.reference = match choice.to_str() {
                Some("first") => WorkspaceReference::First,
                Some(name) if name.starts_with('@') => WorkspaceReference::Saved(
                    refs.saved
                        .iter()
                        .position(|item| item.name == name[1..])
                        .context("缺少所选参照")?,
                ),
                Some("last") => WorkspaceReference::Last,
                _ => WorkspaceReference::Compared,
            };
            set_kind(page, search);
            append(page, search, Some(query.mode), query.hex);
            doc.validate()?;
        }
        Ok(())
    }

    pub(super) fn trim(&mut self, search: &Search) -> Result<()> {
        if let Some(doc) = &mut self.0 {
            let page = &mut doc.pages[doc.active];
            append(page, search, None, page.draft.show_hex);
            doc.validate()?;
        }
        Ok(())
    }

    pub(super) fn export_reference(
        &self,
        args: &ScanArgs,
        refs: &References<'_>,
        search: &Search,
    ) -> Result<Option<Snapshot>> {
        let opts = &args.advanced.documents;
        if opts.save_reference.is_none() {
            return Ok(None);
        }
        let default = self.reference();
        let choice = opts.export_reference.as_deref().unwrap_or(&default);
        Ok(Some(refs.resolve(choice, search)?))
    }

    pub(super) fn finish(
        &mut self,
        args: &ScanArgs,
        refs: &References<'_>,
        export: Option<Snapshot>,
        output: &selection::Outputs,
    ) -> Result<Option<Value>> {
        let opts = &args.advanced.documents;
        if let Some(doc) = &mut self.0 {
            doc.image = output.edited.as_ref().unwrap_or(&output.image).clone();
            doc.pages[doc.active].references = refs.saved.clone();
            if let Some(path) = &opts.save_workspace {
                doc.save(path, opts.overwrite_workspace)?;
            }
        }
        if let (Some(path), Some(image)) = (&opts.save_reference, export) {
            image.save(path, false)?;
        }
        Ok(self.0.as_ref().map(summary))
    }

    pub(super) fn list_pages(&self) -> Result<Output> {
        let doc = self.0.as_ref().context("缺少工作区")?;
        let mut plain = String::new();
        for (index, page) in doc.pages.iter().enumerate() {
            let marker = if index == doc.active { "*" } else { " " };
            writeln!(
                plain,
                "{marker} {}  {}    历史 {}/{}    参照 {}",
                index + 1,
                terminal_field(&page.name),
                cursor(page),
                page.history.len(),
                page.references
                    .iter()
                    .map(|reference| terminal_field(&reference.name).into_owned())
                    .collect::<Vec<_>>()
                    .join("、")
            )?;
        }
        Ok(Output::new(plain, summary(doc)))
    }
}

fn set_kind(page: &mut WorkspacePage, search: &Search) {
    page.draft.options.any_bit = search.family() == SearchFamily::BitOffsets;
    page.draft.options.both_strings = search.family() == SearchFamily::TextEncodings;
    if page.draft.options.both_strings {
        page.draft.query.kind = Kind::Utf8;
    }
    if page.draft.query.mode == Mode::Unknown {
        page.draft.query.mode = Mode::Exact;
    }
}

fn append(page: &mut WorkspacePage, search: &Search, mode: Option<Mode>, hex: bool) {
    page.history.truncate(page.cursor + 1);
    page.history.push(WorkspaceRound {
        results: search.clone(),
        mode,
        duration: None,
        show_hex: hex,
    });
    if page.history.len() > MAX_WORKSPACE_ROUNDS {
        page.history.remove(0);
    }
    page.cursor = page.history.len() - 1;
    page.draft.show_hex = hex;
}

fn cursor(page: &WorkspacePage) -> usize {
    if page.history.is_empty() {
        0
    } else {
        page.cursor + 1
    }
}

fn summary(doc: &ScanWorkspace) -> Value {
    json!({"active":doc.active+1,"base":doc.image.base(),"size":doc.image.len(),"pages":doc.pages.iter().enumerate().map(|(index,page)|{
        json!({"page":index+1,"name":page.name,"history":page.history.len(),"cursor":cursor(page),
            "count":page.result().map(Search::len),"references":page.references.iter().map(|item|&item.name).collect::<Vec<_>>()})
    }).collect::<Vec<_>>()})
}
