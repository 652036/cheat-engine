use crate::{FormatArgs, ImageArgs, Output, TypeArgs, hex_address, load, terminal_field};
use anyhow::{Context, Result, bail, ensure};
use ce_core::{
    Alignment, Editor, FloatMode, Kind, Mode, ModuleMap, Patch, PointerOptions, Progress, Query,
    RangeSpec, Search, Snapshot, StructureField, StructureLayout, Table, TableEntry, ValueType,
    disassemble, inspect_binary_file, parse_address, parse_address_offset, read_structure,
    recheck_pointers, scan_pointers,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

const VALUE_PREVIEW_BYTES: usize = 128;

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
    #[arg(required_unless_present = "resume")]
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
    /// 扫描数据类型，默认 u32，all 同时查找多种数值类型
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
    /// 后续筛选使用的比较基准，可填 first、last 或同布局快照路径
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
    /// 文本匹配忽略 ASCII 大小写
    #[arg(long)]
    ignore_case: bool,
    /// 输出的最高结果数
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    limit: u32,
}

pub fn scan(args: &ScanArgs) -> Result<Output> {
    let (kind, all_numeric) = match args.kind {
        Some(ScanType::All) => (Kind::U32, true),
        Some(ScanType::Single(kind)) => (kind, false),
        None => (Kind::U32, false),
    };
    let mut query = Query {
        kind,
        mode: args.mode.into(),
        value: args.value.clone().unwrap_or_default(),
        value2: args.value2.clone().unwrap_or_default(),
        hex: args.formatting.hex,
        case_sensitive: !args.ignore_case,
        float_mode: args.float_mode.into(),
        value_len: args.formatting.len.unwrap_or_default(),
        bit_start: args.formatting.bit_start,
        percentage: false,
        all_numeric,
    };
    let (mut scan, source) = if let Some(path) = &args.resume {
        let scan =
            Search::load(path).with_context(|| format!("读取扫描会话 {}", path.display()))?;
        query.all_numeric = scan.is_all();
        if let Some(ty) = scan.single_type() {
            query.kind = ty.kind();
            query.value_len = ty.len();
            query.bit_start = ty.bit_start();
        }
        (scan, path)
    } else {
        let path = args.input.as_ref().context("缺少首轮快照文件")?;
        let image = load(path, args.base)?;
        let range = RangeSpec {
            start: args.start,
            end: args.end,
            alignment: match (args.align, &args.suffix) {
                (Some(multiple), _) => Alignment::Multiple(multiple),
                (_, Some(suffix)) => Alignment::Suffix(suffix.clone()),
                _ => Alignment::Any,
            },
        };
        let scan =
            Search::first(&image, &query, &range, &Progress::default()).context("执行首轮扫描")?;
        (scan, path)
    };
    let base = scan.image().base();
    let mut rounds = vec![round_info(&scan, source)];
    let (steps, _) = args.next.as_chunks::<2>();
    let count = steps.len();
    let values = indexed_values(&args.next_value, count)?;
    let values2 = indexed_values(&args.next_value2, count)?;
    let saved = match args.reference.as_deref() {
        Some(path) if path != Path::new("first") && path != Path::new("last") => {
            Some(load(path, base)?)
        }
        _ => None,
    };
    let use_first = args.reference.as_deref() == Some(Path::new("first"));
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let path = Path::new(&step[0]);
        let mode = step[1].to_str().context("扫描模式必须是 UTF-8")?;
        let mode = ScanMode::from_str(mode, true).map_err(anyhow::Error::msg)?;
        let query = Query {
            mode: mode.into(),
            value: values.get(&number).copied().unwrap_or_default().into(),
            value2: values2.get(&number).copied().unwrap_or_default().into(),
            percentage: args.percentage
                && matches!(
                    mode,
                    ScanMode::Between | ScanMode::IncreasedBy | ScanMode::DecreasedBy
                ),
            ..query.clone()
        };
        let image = load(path, base)?;
        let reference = if use_first {
            Some(scan.first_image())
        } else {
            saved.as_ref()
        };
        scan = scan
            .next(&image, &query, reference, &Progress::default())
            .with_context(|| format!("使用 {} 执行第 {} 轮扫描", path.display(), number + 1))?;
        rounds.push(round_info(&scan, path));
    }
    let displayed = scan.len().min(args.limit as usize);
    let all = scan.is_all();
    let mut rows = Vec::with_capacity(displayed);
    let mut plain = format!("第 {} 轮扫描，{} 项匹配\n", scan.round(), scan.len());
    for index in 0..displayed {
        let hit = scan.hit(index).context("扫描结果索引无效")?;
        let bytes = scan.image().read(hit.address, hit.ty.width())?;
        let (value, truncated) = value_preview(hit.ty, bytes, args.formatting.hex);
        let kind = hit.ty.kind();
        let visible = terminal_field(&value);
        if all {
            writeln!(plain, "{}  {kind}  {visible}", hex_address(hit.address))?;
        } else {
            writeln!(plain, "{}  {visible}", hex_address(hit.address))?;
        }
        let mut row = value_row(hit.address, &value);
        row["type"] = json!(kind.to_string());
        row["width"] = json!(hit.ty.width());
        row["value_truncated"] = json!(truncated);
        rows.push(row);
    }
    if displayed < scan.len() {
        writeln!(plain, "显示前 {displayed} 项。使用 --limit 调整输出数量。")?;
    }
    if let Some(path) = &args.save_session {
        scan.save(path, args.overwrite_session)
            .with_context(|| format!("保存扫描会话 {}", path.display()))?;
        writeln!(
            plain,
            "已保存扫描会话 {}，其中包含快照原始字节。",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    let single_type = scan.single_type();
    let type_name = single_type.map_or_else(|| "all".into(), |ty| ty.kind().to_string());
    Ok(Output::new(
        plain,
        json!({
            "rounds": rounds, "count": scan.len(), "type": type_name,
            "width": single_type.map(ValueType::width), "results": rows, "truncated": displayed < scan.len(),
            "saved_session": args.save_session.as_deref().map(display_path)
        }),
    ))
}

fn round_info(scan: &Search, path: &Path) -> Value {
    json!({"round": scan.round(), "path": display_path(path), "count": scan.len()})
}

fn value_preview(ty: ValueType, bytes: &[u8], hex: bool) -> (String, bool) {
    if bytes.len() > VALUE_PREVIEW_BYTES {
        return (
            format!("{} …", byte_text(&bytes[..VALUE_PREVIEW_BYTES])),
            true,
        );
    }
    (
        ty.format(bytes, hex).unwrap_or_else(|_| byte_text(bytes)),
        false,
    )
}

fn display_path(path: &Path) -> String {
    path.display().to_string()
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

#[derive(Args)]
pub struct DumpArgs {
    #[command(flatten)]
    image: ImageArgs,
    /// 起始地址（十六进制）
    #[arg(value_parser = parse_address)]
    address: u64,
    /// 查看原始字节时的长度
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=65_536), conflicts_with = "kind")]
    bytes: u32,
    /// 查看指定类型时的类型名
    #[arg(long = "type", value_name = "类型")]
    kind: Option<Kind>,
    /// 连续读取的同类型数量
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=10_000), requires = "kind")]
    count: u32,
    #[command(flatten)]
    formatting: FormatArgs,
}

pub fn dump(args: &DumpArgs) -> Result<Output> {
    let image = args.image.load()?;
    if let Some(kind) = args.kind {
        let ty = args.formatting.value_type(kind)?;
        let len = ty
            .width()
            .checked_mul(args.count as usize)
            .context("输出长度溢出")?;
        ensure!(len <= 65_536, "一次最多读取 65,536 字节");
        let data = image.read(args.address, len)?;
        let mut plain = String::new();
        let mut rows = Vec::with_capacity(args.count as usize);
        for (index, bytes) in data.chunks_exact(ty.width()).enumerate() {
            let address = args.address + (index * ty.width()) as u64;
            let value = ty.format(bytes, args.formatting.hex)?;
            writeln!(
                plain,
                "{}  {}",
                hex_address(address),
                terminal_field(&value)
            )?;
            rows.push(value_row(address, &value));
        }
        return Ok(Output::new(
            plain,
            json!({"type": kind.to_string(), "results": rows}),
        ));
    }
    let data = image.read(args.address, args.bytes as usize)?;
    let mut plain = String::new();
    for (index, row) in data.chunks(16).enumerate() {
        let address = args.address + (index * 16) as u64;
        let ascii: String = row
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    char::from(b)
                } else {
                    '.'
                }
            })
            .collect();
        writeln!(
            plain,
            "{}  {:<47}  {ascii}",
            hex_address(address),
            byte_text(row)
        )?;
    }
    Ok(Output::new(
        plain,
        json!({"address": args.address, "bytes": data}),
    ))
}

fn byte_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (index, byte) in bytes.iter().enumerate() {
        if index != 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02X}");
    }
    out
}

fn value_row(address: u64, value: &str) -> Value {
    json!({"address": address, "address_hex": hex_address(address), "value": value})
}

#[derive(Args)]
pub(crate) struct SaveArgs {
    /// 写入指定输出文件
    #[arg(long)]
    out: PathBuf,
    /// 允许替换已有输出文件
    #[arg(long)]
    overwrite: bool,
}

impl SaveArgs {
    fn snapshot(&self, snapshot: &Snapshot) -> Result<()> {
        snapshot
            .save(&self.out, self.overwrite)
            .with_context(|| format!("保存快照 {}", self.out.display()))
    }
}

#[derive(Args)]
pub struct EditArgs {
    #[command(flatten)]
    image: ImageArgs,
    /// 写入地址（十六进制）
    #[arg(value_parser = parse_address)]
    address: u64,
    /// 修改后的内容
    #[arg(allow_hyphen_values = true)]
    value: String,
    #[command(flatten)]
    ty: TypeArgs,
    #[command(flatten)]
    save: SaveArgs,
}

pub fn edit(args: &EditArgs) -> Result<Output> {
    let image = args.image.load()?;
    let ty = args.ty.formatting.value_type(args.ty.kind)?;
    let patch = typed_patch(
        &image,
        args.address,
        ty,
        args.ty.formatting.hex,
        &args.value,
    )?;
    let changed = save_patch(image, Some(patch), &args.save)?;
    Ok(saved_edit(&args.save.out, changed))
}

pub(crate) fn typed_patch(
    image: &Snapshot,
    address: u64,
    ty: ValueType,
    hex: bool,
    value: &str,
) -> Result<Patch> {
    let old = image.read(address, ty.width())?;
    Ok(Patch {
        address,
        bytes: ty.encode(value, old, hex)?,
    })
}

fn save_patch(image: Snapshot, patch: Option<Patch>, save: &SaveArgs) -> Result<bool> {
    let mut editor = Editor::new(image);
    let changed = patch
        .map(|patch| editor.apply(vec![patch]))
        .transpose()?
        .unwrap_or(false);
    save.snapshot(editor.image())?;
    Ok(changed)
}

fn saved_edit(path: &Path, changed: bool) -> Output {
    Output::new(
        format!("已保存快照 {}\n", terminal_field(&path.to_string_lossy())),
        json!({"path": display_path(path), "changed": changed}),
    )
}

#[derive(Subcommand)]
pub enum TableCommand {
    /// 解析地址表并读取每个条目的值
    Watch {
        #[command(flatten)]
        table: TableArgs,
        /// 输出的最高条目数
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=20_000))]
        limit: u32,
    },
    /// 修改一个条目的值并保存快照
    Edit(TablePatchArgs),
    /// 在单份快照上应用一次锁定值并保存
    Freeze(TablePatchArgs),
    /// 将受支持的数据和地址条目导出为 CT 文件
    Export {
        table: PathBuf,
        #[command(flatten)]
        save: SaveArgs,
    },
}

#[derive(Args)]
pub struct TableArgs {
    #[command(flatten)]
    image: ImageArgs,
    /// CT 地址表文件
    table: PathBuf,
    /// 指针宽度（4 或 8 字节）
    #[arg(long, default_value_t = 8)]
    pointer_width: usize,
    /// 模块基址，形式如 主模块=10000000，可重复使用
    #[arg(long)]
    module: Vec<String>,
}

#[derive(Args)]
pub struct TablePatchArgs {
    #[command(flatten)]
    table: TableArgs,
    /// 条目 ID
    id: u64,
    /// 修改或锁定的内容
    #[arg(allow_hyphen_values = true)]
    value: String,
    #[command(flatten)]
    save: SaveArgs,
}

pub fn table(command: &TableCommand) -> Result<Output> {
    match command {
        TableCommand::Watch { table, limit } => watch_table(table, *limit as usize),
        TableCommand::Edit(args) => patch_table(args, false),
        TableCommand::Freeze(args) => patch_table(args, true),
        TableCommand::Export { table, save } => {
            let import = Table::load(table)?;
            import.table.save(&save.out, save.overwrite)?;
            let mut plain = format!(
                "已导出地址表 {}\n",
                terminal_field(&save.out.to_string_lossy())
            );
            append_warnings(&mut plain, &import.warnings)?;
            Ok(Output::new(
                plain,
                json!({"path": display_path(&save.out), "warnings": import.warnings}),
            ))
        }
    }
}

fn module_map(args: &TableArgs) -> Result<ModuleMap> {
    ensure!(
        matches!(args.pointer_width, 4 | 8),
        "指针宽度须为 4 或 8 字节"
    );
    let mut modules = ModuleMap::new();
    for spec in &args.module {
        let (name, address) = spec
            .split_once('=')
            .context("模块基址应采用 名称=地址 格式")?;
        ensure!(!name.trim().is_empty(), "模块名称不能为空");
        ensure!(
            modules
                .insert(name.into(), parse_address(address)?)
                .is_none(),
            "模块 {name} 重复"
        );
    }
    Ok(modules)
}

fn watch_table(args: &TableArgs, limit: usize) -> Result<Output> {
    let image = args.image.load()?;
    let import = Table::load(&args.table)?;
    let modules = module_map(args)?;
    let mut plain = String::new();
    let mut rows = Vec::new();
    let mut entries: Vec<(&TableEntry, usize)> = import
        .table
        .entries
        .iter()
        .rev()
        .map(|entry| (entry, 0))
        .collect();
    while rows.len() < limit {
        let Some((entry, depth)) = entries.pop() else {
            break;
        };
        entries.extend(entry.children.iter().rev().map(|child| (child, depth + 1)));
        let formatted = entry.value_type.map(|ty| {
            watch_value(
                &import.table,
                entry,
                ty,
                &image,
                args.pointer_width,
                &modules,
            )
        });
        let indentation = "  ".repeat(depth);
        write!(
            plain,
            "{indentation}{}  {}",
            entry.id,
            terminal_field(&entry.description)
        )?;
        let (value, error, truncated) = match formatted {
            Some(Ok((value, truncated))) => {
                write!(plain, "  {}", terminal_field(&value))?;
                (Some(value), None, truncated)
            }
            Some(Err(error)) => {
                let error = error.to_string();
                write!(plain, "  [{}]", terminal_field(&error))?;
                (None, Some(error), false)
            }
            None => (None, None, false),
        };
        writeln!(plain)?;
        rows.push(json!({
            "id": entry.id, "name": entry.description, "depth": depth,
            "address": entry.address, "value": value, "error": error, "value_truncated": truncated
        }));
    }
    let truncated = !entries.is_empty();
    if truncated {
        writeln!(plain, "显示前 {limit} 项。使用 --limit 调整输出数量。")?;
    }
    append_warnings(&mut plain, &import.warnings)?;
    Ok(Output::new(
        plain,
        json!({"entries": rows, "warnings": import.warnings, "truncated": truncated}),
    ))
}

fn watch_value(
    table: &Table,
    entry: &TableEntry,
    ty: ValueType,
    image: &Snapshot,
    pointer_width: usize,
    modules: &ModuleMap,
) -> ce_core::Result<(String, bool)> {
    if ty.width() <= VALUE_PREVIEW_BYTES {
        return table
            .read(entry.id, image, pointer_width, modules)
            .map(|value| (value, false));
    }
    let address = table.resolve(entry.id, image, pointer_width, modules)?;
    Ok(value_preview(
        ty,
        image.read(address, ty.width())?,
        entry.show_hex,
    ))
}

fn patch_table(args: &TablePatchArgs, freeze: bool) -> Result<Output> {
    let image = args.table.image.load()?;
    let import = Table::load(&args.table.table)?;
    let modules = module_map(&args.table)?;
    let width = args.table.pointer_width;
    let patch = if freeze {
        import
            .table
            .freeze_patch(args.id, &image, width, &modules, &args.value)?
    } else {
        Some(
            import
                .table
                .edit_patch(args.id, &image, width, &modules, &args.value)?,
        )
    };
    let changed = save_patch(image, patch, &args.save)?;
    let mut output = saved_edit(&args.save.out, changed);
    append_warnings(&mut output.plain, &import.warnings)?;
    output.json["warnings"] = json!(import.warnings);
    Ok(output)
}

fn append_warnings(plain: &mut String, warnings: &[String]) -> Result<()> {
    for warning in warnings {
        writeln!(plain, "警告：{}", terminal_field(warning))?;
    }
    Ok(())
}

#[derive(Args)]
pub struct PointerArgs {
    #[command(flatten)]
    image: ImageArgs,
    /// 被指向的地址（十六进制）
    #[arg(value_parser = parse_address)]
    target: u64,
    /// 指针宽度（4 或 8 字节）
    #[arg(long, default_value_t = 8)]
    pointer_width: usize,
    /// 指针链最大深度
    #[arg(long, default_value_t = 3)]
    max_depth: usize,
    /// 指针之后允许增加的最大距离（十进制字节数）
    #[arg(long, default_value_t = 4096)]
    max_offset: u64,
    /// 指针地址的对齐字节数，0 表示指针宽度
    #[arg(long, default_value_t = 0)]
    align: u64,
    /// 返回的最高结果数
    #[arg(long, default_value_t = 1000)]
    max_results: usize,
    /// 使用另一快照验证指针链
    #[arg(long)]
    recheck: Option<PathBuf>,
    /// 复核时的目标地址（十六进制），默认沿用原目标
    #[arg(long, requires = "recheck", value_parser = parse_address)]
    recheck_target: Option<u64>,
}

pub fn pointers(args: &PointerArgs) -> Result<Output> {
    let image = args.image.load()?;
    let options = PointerOptions {
        pointer_width: args.pointer_width,
        max_depth: args.max_depth,
        max_offset: args.max_offset,
        alignment: args.align,
        max_results: args.max_results,
    };
    let result = scan_pointers(&image, args.target, &options, &Progress::default())?;
    let mut plain = format!("找到 {} 条指针链\n", result.paths.len());
    let checked = if let Some(path) = &args.recheck {
        let other = load(path, args.image.base)?;
        let target = args.recheck_target.unwrap_or(args.target);
        let checked = recheck_pointers(
            &other,
            target,
            &result.paths,
            args.pointer_width,
            &Progress::default(),
        )?;
        writeln!(plain, "复核后保留 {} 条指针链", checked.len())?;
        Some(checked)
    } else {
        None
    };
    for path in checked.as_ref().unwrap_or(&result.paths) {
        writeln!(plain, "{path}")?;
    }
    if result.truncated {
        writeln!(plain, "已达到搜索或输出上限。")?;
    }
    Ok(Output::new(
        plain,
        json!({
            "paths": result.paths, "truncated": result.truncated, "rechecked": checked
        }),
    ))
}

#[derive(Subcommand)]
pub enum AnalyzeCommand {
    /// 显示可执行文件格式、架构和节区
    Binary { input: PathBuf },
    /// 列出 CSX 文件或 CT 地址表中的结构布局
    Layouts { input: PathBuf },
    /// 反汇编快照中的一段 x86 字节
    Disassemble {
        #[command(flatten)]
        image: ImageArgs,
        /// 第一条指令的地址（十六进制）
        #[arg(value_parser = parse_address)]
        address: u64,
        /// 读取的字节数
        #[arg(long, default_value_t = 64)]
        bytes: usize,
        /// 指令模式（32 或 64 位）
        #[arg(long, default_value_t = 64)]
        bitness: u32,
        /// 输出的最高指令数
        #[arg(long, default_value_t = 32)]
        instructions: usize,
    },
    /// 按字段偏移和类型解读结构
    Structure {
        #[command(flatten)]
        image: ImageArgs,
        /// 结构开始地址（十六进制）
        #[arg(value_parser = parse_address)]
        address: u64,
        /// 字段名:十六进制偏移:类型[:长度]，可重复使用
        #[arg(long, required_unless_present = "layout")]
        field: Vec<String>,
        /// 从 CSX 文件或 CT 地址表载入字段布局
        #[arg(long, conflicts_with = "field")]
        layout: Option<PathBuf>,
        /// 使用文件中指定编号的结构，编号从 1 开始
        #[arg(long, requires = "layout", value_parser = clap::value_parser!(u32).range(1..))]
        layout_index: Option<u32>,
    },
}

pub fn analyze(command: &AnalyzeCommand) -> Result<Output> {
    match command {
        AnalyzeCommand::Binary { input } => {
            let info = inspect_binary_file(input)?;
            let bits = if info.is_64 { 64 } else { 32 };
            let mut plain = format!(
                "{} · {} · {} 位 · {} 字节\n入口 {}  映像基址 {}\n",
                info.format,
                info.architecture,
                bits,
                info.file_size,
                hex_address(info.entry_point),
                hex_address(info.image_base)
            );
            for section in &info.sections {
                writeln!(
                    plain,
                    "{}  {}  {} 字节  {}",
                    hex_address(section.address),
                    section.name,
                    section.size,
                    section.kind
                )?;
            }
            Ok(Output::new(plain, serde_json::to_value(info)?))
        }
        AnalyzeCommand::Layouts { input } => list_layouts(input),
        AnalyzeCommand::Disassemble {
            image,
            address,
            bytes,
            bitness,
            instructions,
        } => {
            let rows = disassemble(&image.load()?, *address, *bytes, *bitness, *instructions)?;
            let mut plain = String::new();
            for row in &rows {
                writeln!(
                    plain,
                    "{}  {:<44}  {}",
                    hex_address(row.address),
                    byte_text(&row.bytes),
                    row.text
                )?;
            }
            Ok(Output::new(plain, json!({"instructions": rows})))
        }
        AnalyzeCommand::Structure {
            image,
            address,
            field,
            layout,
            layout_index,
        } => {
            let (layout, warnings) = match layout {
                Some(path) => select_layout(path, *layout_index)?,
                None => (
                    StructureLayout {
                        name: String::new(),
                        fields: field
                            .iter()
                            .map(|field| structure_field(field))
                            .collect::<Result<Vec<_>>>()?,
                    },
                    Vec::new(),
                ),
            };
            inspect_structure(&image.load()?, *address, &layout, &warnings)
        }
    }
}

fn list_layouts(path: &Path) -> Result<Output> {
    let imported =
        StructureLayout::load(path).with_context(|| format!("读取结构布局 {}", path.display()))?;
    let mut plain = format!("{} 个结构布局\n", imported.layouts.len());
    let mut rows = Vec::with_capacity(imported.layouts.len());
    for (index, layout) in imported.layouts.iter().enumerate() {
        let index = index + 1;
        writeln!(
            plain,
            "{index}  {}  {} 个字段",
            terminal_field(&layout.name),
            layout.fields.len()
        )?;
        rows.push(json!({
            "index": index,
            "name": layout.name,
            "fields": layout.fields.iter().map(field_schema).collect::<Vec<_>>(),
        }));
    }
    append_warnings(&mut plain, &imported.warnings)?;
    Ok(Output::new(
        plain,
        json!({"layouts": rows, "warnings": imported.warnings}),
    ))
}

fn select_layout(path: &Path, index: Option<u32>) -> Result<(StructureLayout, Vec<String>)> {
    let imported =
        StructureLayout::load(path).with_context(|| format!("读取结构布局 {}", path.display()))?;
    let count = imported.layouts.len();
    if count == 0 {
        if let Some(warning) = imported.warnings.first() {
            bail!("文件中没有可读取的结构布局（{warning}）");
        }
        bail!("文件中没有可读取的结构布局");
    }
    let index = match index {
        Some(index) => index as usize,
        None if count == 1 => 1,
        None => bail!("文件包含 {count} 个结构布局，请使用 --layout-index 选择"),
    };
    let layout = imported
        .layouts
        .into_iter()
        .nth(index - 1)
        .with_context(|| format!("结构编号 {index} 超出范围，文件包含 {count} 个结构布局"))?;
    Ok((layout, imported.warnings))
}

fn inspect_structure(
    image: &Snapshot,
    address: u64,
    layout: &StructureLayout,
    warnings: &[String],
) -> Result<Output> {
    let bytes = layout.fields.iter().fold(0_usize, |sum, field| {
        sum.saturating_add(field.value_type.width())
    });
    ensure!(bytes <= 4 * 1024 * 1024, "每次最多读取 4 MiB 的结构字段");
    let rows = read_structure(image, address, &layout.fields);
    let mut plain = String::new();
    if !layout.name.is_empty() {
        writeln!(
            plain,
            "{}  {}",
            terminal_field(&layout.name),
            hex_address(address)
        )?;
    }
    let mut output = Vec::with_capacity(rows.len());
    for (row, field) in rows.into_iter().zip(&layout.fields) {
        let value = row.value.as_deref().or(row.error.as_deref()).unwrap_or("—");
        let kind = field.value_type.kind();
        let offset = row.offset.unsigned_abs();
        let sign = if row.offset < 0 { '-' } else { '+' };
        writeln!(
            plain,
            "{sign}{offset:X}  {}  {kind}  {}",
            terminal_field(&row.name),
            terminal_field(value)
        )?;
        let mut schema = field_schema(field);
        schema["address"] = json!(row.address);
        schema["value"] = json!(row.value);
        schema["error"] = json!(row.error);
        output.push(schema);
    }
    append_warnings(&mut plain, warnings)?;
    let name = (!layout.name.is_empty()).then_some(&layout.name);
    Ok(Output::new(
        plain,
        json!({"layout": name, "fields": output, "warnings": warnings}),
    ))
}

fn field_schema(field: &StructureField) -> Value {
    json!({
        "name": field.name,
        "offset": field.offset,
        "type": field.value_type.kind().to_string(),
        "width": field.value_type.width(),
        "length": field.value_type.len(),
        "bit_start": field.value_type.bit_start(),
        "hex": field.show_hex,
    })
}

fn structure_field(text: &str) -> Result<StructureField> {
    let parts = text.split(':').collect::<Vec<_>>();
    let (name, offset, kind, length) = match parts.as_slice() {
        [name, offset, kind] => (*name, *offset, *kind, 0),
        [name, offset, kind, length] => (
            *name,
            *offset,
            *kind,
            length.parse().context("字段长度无效")?,
        ),
        _ => bail!("字段应采用 名称:偏移:类型[:长度] 格式"),
    };
    ensure!(!name.trim().is_empty(), "字段名不能为空");
    Ok(StructureField {
        name: name.into(),
        offset: parse_address_offset(offset)?,
        value_type: ValueType::new(kind.parse()?, length)?,
        show_hex: false,
    })
}
