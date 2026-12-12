use super::*;

mod paths;
mod print;
mod references;
mod selection;
mod workspace;
use references::References;

#[derive(Clone, Copy)]
enum ScanType {
    Single(Kind),
    All,
}

impl FromStr for ScanType {
    type Err = ce_core::Error;

    fn from_str(text: &str) -> ce_core::Result<Self> {
        if text.eq_ignore_ascii_case("all") {
            Ok(Self::All)
        } else {
            Ok(Self::Single(text.parse()?))
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ScanMode {
    Exact,
    Between,
    Greater,
    Less,
    Unknown,
    Changed,
    Unchanged,
    Increased,
    Decreased,
    IncreasedBy,
    DecreasedBy,
    Refresh,
}

impl From<ScanMode> for Mode {
    fn from(mode: ScanMode) -> Self {
        match mode {
            ScanMode::Exact => Self::Exact,
            ScanMode::Between => Self::Between,
            ScanMode::Greater => Self::Greater,
            ScanMode::Less => Self::Less,
            ScanMode::Unknown => Self::Unknown,
            ScanMode::Changed => Self::Changed,
            ScanMode::Unchanged => Self::Unchanged,
            ScanMode::Increased => Self::Increased,
            ScanMode::Decreased => Self::Decreased,
            ScanMode::IncreasedBy => Self::IncreasedBy,
            ScanMode::DecreasedBy => Self::DecreasedBy,
            ScanMode::Refresh => Self::Refresh,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum FloatCompare {
    Exact,
    Rounded,
    Extreme,
    Truncated,
}

impl From<FloatCompare> for FloatMode {
    fn from(mode: FloatCompare) -> Self {
        match mode {
            FloatCompare::Exact => Self::Exact,
            FloatCompare::Rounded => Self::Rounded,
            FloatCompare::Extreme => Self::Extreme,
            FloatCompare::Truncated => Self::Truncated,
        }
    }
}

#[derive(Args)]
pub struct ScanArgs {
    /// 首轮原始快照文件
    #[arg(required_unless_present_any=["resume","workspace"])]
    input: Option<PathBuf>,
    /// 快照基址（十六进制）
    #[arg(long, default_value = "0", value_parser = parse_address)]
    base: u64,
    /// 从已保存的 .cescan 会话继续，沿用其基址和数据类型
    #[arg(long, conflicts_with_all = ["input", "base", "kind", "mode", "value", "value2", "start", "end", "align", "suffix", "len", "bit_start"])]
    resume: Option<PathBuf>,
    /// 将结果与比较快照的原始字节写入 .cescan 文件
    #[arg(long)]
    save_session: Option<PathBuf>,
    /// 允许替换已有扫描会话文件
    #[arg(long, requires = "save_session")]
    overwrite_session: bool,
    /// 扫描类型，默认 u32。all 查找多种数值，也可使用 u16be、i32le:2、f64be 等格式
    #[arg(long = "type", value_name = "类型")]
    kind: Option<ScanType>,
    #[command(flatten)]
    formatting: FormatArgs,
    /// 首轮扫描模式
    #[arg(long, value_enum, default_value = "exact")]
    mode: ScanMode,
    /// 首轮查询值或范围下限
    #[arg(long, allow_hyphen_values = true)]
    value: Option<String>,
    /// 首轮范围上限
    #[arg(long, allow_hyphen_values = true)]
    value2: Option<String>,
    /// 下轮快照和筛选模式，可重复使用
    #[arg(long, num_args = 2, value_names = ["文件", "模式"])]
    next: Vec<OsString>,
    /// 下轮查询值，形式如 1=73 或 2=1000，编号从 1 开始
    #[arg(long)]
    next_value: Vec<String>,
    /// 下轮查询范围上限，形式如 1=120
    #[arg(long)]
    next_value2: Vec<String>,
    /// 后续筛选使用的比较基准，可填 first、last、previous、compared、@名称 或同布局快照路径
    #[arg(long, requires = "next")]
    reference: Option<PathBuf>,
    /// 后续范围或变化量按百分比解释
    #[arg(long, requires = "next")]
    percentage: bool,
    /// 扫描起始地址（包含，十六进制）
    #[arg(long, value_parser = parse_address)]
    start: Option<u64>,
    /// 扫描末尾地址（包含，十六进制）
    #[arg(long, value_parser = parse_address)]
    end: Option<u64>,
    /// 只扫描指定字节数的整数倍地址
    #[arg(long, conflicts_with = "suffix")]
    align: Option<u64>,
    /// 只扫描匹配十六进制后缀的地址
    #[arg(long)]
    suffix: Option<String>,
    /// 浮点比较方式
    #[arg(long, value_enum, default_value = "exact")]
    float_mode: FloatCompare,
    /// 文本匹配忽略大小写（编码后宽度保持一致）
    #[arg(long)]
    ignore_case: bool,
    /// 输出的最高结果数
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    limit: u32,
    #[command(flatten)]
    advanced: Box<Advanced>,
}

#[derive(Args)]
struct Advanced {
    /// 首轮保留不符合条件的项
    #[arg(long, conflicts_with = "resume")]
    inverse: bool,
    /// 对指定的后续轮次反向筛选，编号从 1 开始，可重复或逗号分隔
    #[arg(long, requires = "next", value_delimiter = ',')]
    next_inverse: Vec<usize>,
    /// 在每个字节的 8 个起始位尝试匹配位序列
    #[arg(long,conflicts_with_all=["resume","bit_start"])]
    any_bit: bool,
    /// 位序列查询值用十进制表示，可配合 --len 设定位数
    #[arg(long)]
    decimal_bits: bool,
    /// 同时匹配 UTF-8 和 UTF-16 LE
    #[arg(long, conflicts_with = "resume")]
    both_strings: bool,
    /// 直接读取转储中的指定段，编号从 0 开始，也适用于 --next
    #[arg(long,conflicts_with_all=["base","resume"])]
    dump_region: Option<usize>,
    /// 转储段内偏移，十六进制
    #[arg(long,requires="dump_region",value_parser=parse_address)]
    dump_offset: Option<u64>,
    /// 从转储中读取的字节数，十进制
    #[arg(long, requires = "dump_region")]
    dump_len: Option<u64>,
    /// 记录命名快照，0=开始，1=首次后续快照的名称，可多次指定
    #[arg(long)]
    remember: Vec<String>,
    /// 为指定后续轮次选择参照，例如 2=@开始、3=first 或 1=ref.bin
    #[arg(long, requires = "next")]
    reference_at: Vec<String>,
    #[command(flatten)]
    selection: selection::SelectionArgs,
    #[command(flatten)]
    documents: workspace::WorkspaceArgs,
}

fn indexed_values(args: &[String], rounds: usize) -> Result<BTreeMap<usize, &str>> {
    let mut values = BTreeMap::new();
    for arg in args {
        let (index, value) = arg
            .split_once('=')
            .context("后续查询值应采用 编号=值 格式")?;
        let index: usize = index.parse().context("后续查询值的编号无效")?;
        ensure!(
            (1..=rounds).contains(&index),
            "后续查询编号 {index} 没有对应的 --next"
        );
        ensure!(
            values.insert(index, value).is_none(),
            "后续查询编号 {index} 的值重复"
        );
    }
    Ok(values)
}

impl ScanArgs {
    fn image(&self, path: &Path, base: u64) -> Result<Snapshot> {
        let Some(index) = self.advanced.dump_region else {
            return load(path, base);
        };
        let dump = DumpFile::open(path)?;
        let region = dump.regions().get(index).context("转储段编号无效")?;
        let offset = self.advanced.dump_offset.unwrap_or_default();
        let len = self
            .advanced
            .dump_len
            .unwrap_or_else(|| region.len.saturating_sub(offset));
        dump.range(index, offset, len).context("读取指定转储段")
    }
    fn query(&self) -> Query {
        let (kind, all_numeric) = match self.kind {
            Some(ScanType::All) => (Kind::U32, true),
            Some(ScanType::Single(kind)) => (kind, false),
            None => (Kind::U32, false),
        };
        Query {
            kind,
            mode: self.mode.into(),
            value: self.value.clone().unwrap_or_default(),
            value2: self.value2.clone().unwrap_or_default(),
            hex: self.formatting.hex,
            case_sensitive: !self.ignore_case,
            float_mode: self.float_mode.into(),
            value_len: self.formatting.len.unwrap_or_default(),
            bit_start: self.formatting.bit_start,
            percentage: false,
            all_numeric,
        }
    }

    fn initial(&self, query: &mut Query, options: &SearchOptions) -> Result<(Search, &Path)> {
        if let Some(path) = &self.resume {
            let scan =
                Search::load(path).with_context(|| format!("读取扫描会话 {}", path.display()))?;
            query.all_numeric = scan.is_all();
            let ty = scan.types().next().context("扫描会话缺少数据类型")?;
            query.kind = if scan.is_all() { Kind::U32 } else { ty.kind() };
            query.value_len = ty.len();
            query.bit_start = ty.bit_start();
            Ok((scan, path))
        } else {
            let path = self.input.as_ref().context("缺少首轮快照文件")?;
            let image = self.image(path, self.base)?;
            Ok((self.first_in(&image, query, options)?, path))
        }
    }
    fn first_in(&self, image: &Snapshot, query: &Query, options: &SearchOptions) -> Result<Search> {
        let range = RangeSpec {
            start: self.start,
            end: self.end,
            alignment: match (self.align, &self.suffix) {
                (Some(multiple), _) => Alignment::Multiple(multiple),
                (_, Some(suffix)) => Alignment::Suffix(suffix.clone()),
                _ => Alignment::Any,
            },
        };
        Search::first_with_options(image, query, &range, options, &Progress::default())
            .context("执行首轮扫描")
    }
}

pub fn scan(args: &ScanArgs) -> Result<Output> {
    let (steps, _) = args.next.as_chunks::<2>();
    let count = steps.len();
    let advanced = &args.advanced;
    let values = indexed_values(&args.next_value, count)?;
    let upper = indexed_values(&args.next_value2, count)?;
    let choices = indexed_values(&advanced.reference_at, count)?;
    ensure!(
        advanced
            .next_inverse
            .iter()
            .all(|n| (1..=count).contains(n)),
        "--next-inverse 的编号没有对应的 --next"
    );
    let mut document = workspace::Document::open(args)?;
    if advanced.documents.list_pages {
        return document.list_pages();
    }
    paths::validate(args)?;
    let mut refs = References::new(&advanced.remember, count)?;
    let mut query = args.query();
    let mut options = SearchOptions {
        inverse: advanced.inverse,
        any_bit: advanced.any_bit,
        decimal_bits: advanced.decimal_bits,
        both_strings: advanced.both_strings,
    };
    let (mut result, source) = document.begin(args, &mut query, &mut options, &mut refs)?;
    refs.capture(0, document.current().unwrap_or_else(|| result.image()))?;
    let default_reference = document.reference();
    let base = result.image().base();
    let mut rounds = vec![round_info(&result, source)];
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let path = Path::new(&step[0]);
        let mode = step[1].to_str().context("扫描模式必须是 UTF-8")?;
        let mode = ScanMode::from_str(mode, true).map_err(anyhow::Error::msg)?;
        let query = Query {
            mode: mode.into(),
            value: values.get(&number).copied().unwrap_or_default().into(),
            value2: upper.get(&number).copied().unwrap_or_default().into(),
            percentage: args.percentage
                && matches!(
                    mode,
                    ScanMode::Between | ScanMode::IncreasedBy | ScanMode::DecreasedBy
                ),
            ..query.clone()
        };
        options.inverse = advanced.next_inverse.contains(&number);
        let choice = choices
            .get(&number)
            .map(Path::new)
            .or(args.reference.as_deref())
            .unwrap_or(&default_reference);
        let reference = refs.resolve(choice, &result)?;
        let image = if path == Path::new("@current") {
            document
                .current()
                .context("@current 需要已打开的工作区")?
                .clone()
        } else {
            args.image(path, base)?
        };
        refs.previous = Some(result.image().clone());
        result = result
            .next_with_options(
                &image,
                &query,
                Some(&reference),
                &options,
                &Progress::default(),
            )
            .with_context(|| {
                format!(
                    "使用 {} 执行第 {} 轮扫描",
                    path.display(),
                    result.round() + 1
                )
            })?;
        refs.capture(number, result.image())?;
        document.record(&result, &query, options, choice, &refs)?;
        let mut entry = round_info(&result, path);
        entry["reference"] = json!(display_path(choice));
        entry["inverse"] = json!(options.inverse);
        rounds.push(entry);
    }
    let selection = &advanced.selection;
    let result = selection.filter(result)?;
    if selection.filters_rows() {
        document.trim(&result)?;
    }
    let export = document.export_reference(args, &refs, &result)?;
    let outputs = selection.apply(&result, &refs, args, document.current())?;
    let summary = document.finish(args, &refs, export, &outputs)?;
    print::report(args, &result, rounds, outputs, summary)
}

fn round_info(scan: &Search, path: &Path) -> Value {
    json!({"round":scan.round(),"path":display_path(path),"count":scan.len()})
}
