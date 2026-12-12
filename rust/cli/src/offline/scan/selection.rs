use super::*;

#[derive(Args)]
pub(super) struct SelectionArgs {
    /// 仅保留指定行，例如 1-3,5。行号从 1 开始，按筛选前结果编号
    #[arg(long, conflicts_with = "exclude_rows")]
    keep_rows: Option<String>,
    /// 排除指定行，例如 2,4-8，保存的会话反映此筛选
    #[arg(long)]
    exclude_rows: Option<String>,
    /// 选择用于输出和批量修改的行，按筛选后结果编号
    #[arg(long)]
    rows: Option<String>,
    /// 指定同布局当前快照，用于展示、导出和批量修改
    #[arg(long)]
    pub(super) apply_to: Option<PathBuf>,
    /// 将指定行修改为给定值，写入 --out 指定的独立文件
    #[arg(long,requires_all=["rows","out"],conflicts_with="restore",allow_hyphen_values=true)]
    batch_value: Option<String>,
    /// 从 first、previous、compared、last、@名称 或同布局文件还原指定行
    #[arg(long,requires_all=["rows","out"])]
    pub(super) restore: Option<PathBuf>,
    /// 修改后的独立快照文件
    #[arg(long)]
    pub(super) out: Option<PathBuf>,
    /// 允许覆盖 --out 的已存在文件
    #[arg(long, requires = "out")]
    pub(super) overwrite: bool,
    /// 流式写入 CSV；未指定 --rows 时导出全部匹配项
    #[arg(long)]
    pub(super) export_csv: Option<PathBuf>,
    /// 允许替换已有 CSV
    #[arg(long, requires = "export_csv")]
    pub(super) overwrite_csv: bool,
}

pub(super) struct Outputs {
    pub(super) rows: ResultRows,
    pub(super) image: Snapshot,
    pub(super) edits: Option<bool>,
    pub(super) edited: Option<Snapshot>,
}

fn parse_rows(text: &str, count: usize) -> Result<ResultRows> {
    ensure!(text.len() <= 65536, "行号列表过长，请改用范围");
    let mut ranges = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        let (first, last) = token.split_once('-').unwrap_or((token, token));
        let first: usize = first.trim().parse().context("起始行号无效")?;
        let last: usize = last.trim().parse().context("末尾行号无效")?;
        ensure!(
            first > 0 && first <= last && last <= count,
            "选区 {token} 无效，结果共 {count} 行"
        );
        ranges.push(first - 1..last);
    }
    ranges.sort_unstable_by_key(|range| range.start);
    let mut rows = ResultRows::default();
    for range in ranges {
        rows.add(range);
    }
    Ok(rows)
}

impl SelectionArgs {
    pub(super) fn filters_rows(&self) -> bool {
        self.keep_rows.is_some() || self.exclude_rows.is_some()
    }

    pub(super) fn filter(&self, search: Search) -> Result<Search> {
        if let Some(spec) = self.keep_rows.as_ref().or(self.exclude_rows.as_ref()) {
            let rows = parse_rows(spec, search.len())?;
            Ok(search.filter_rows(&rows, self.keep_rows.is_some(), &Progress::default())?)
        } else {
            Ok(search)
        }
    }

    pub(super) fn apply(
        &self,
        search: &Search,
        refs: &References<'_>,
        args: &ScanArgs,
        current: Option<&Snapshot>,
    ) -> Result<Outputs> {
        let rows = if let Some(spec) = &self.rows {
            parse_rows(spec, search.len())?
        } else {
            ResultRows::all(search.len())
        };
        let image = if let Some(path) = &self.apply_to {
            load(path, search.image().base())?
        } else {
            current.unwrap_or_else(|| search.image()).clone()
        };
        ensure!(
            image.same_layout(search.image()),
            "当前快照与扫描结果布局不匹配"
        );
        if self.export_csv.is_some() {
            ensure!(
                rows.len() <= ce_core::MAX_CSV_ROWS,
                "请先用 --rows 将导出范围缩小到一百万行以内"
            );
        }
        let mut edited = None;
        let edits = if let Some(path) = &self.out {
            let source;
            let change = if let Some(text) = &self.batch_value {
                RowEdit::Value(text, args.formatting.hex)
            } else {
                let reference = self
                    .restore
                    .as_deref()
                    .context("--out 需要指定 --batch-value 或 --restore")?;
                source = refs.resolve(reference, search)?;
                RowEdit::Restore(&source)
            };
            let patches = search.prepare_edits(&image, &rows, change)?;
            let mut editor = Editor::new(image.clone());
            let changed = editor.apply(patches)?;
            editor.image().save(path, self.overwrite)?;
            edited = Some(editor.image().clone());
            Some(changed)
        } else {
            None
        };
        if let Some(path) = &self.export_csv {
            search.export_csv(
                path,
                self.overwrite_csv,
                &image,
                &rows,
                &Progress::default(),
            )?;
        }
        Ok(Outputs {
            rows,
            image,
            edits,
            edited,
        })
    }
}
