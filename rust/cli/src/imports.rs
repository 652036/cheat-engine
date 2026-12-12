use crate::{ImageArgs, Output, hex_address, terminal_field};
use anyhow::{Context, Result, ensure};
use ce_core::{
    Kind, Progress,
    imports::{
        LegacyFile, LegacyHeader, MAX_PARTS, ModuleBase, PointerSettings, SavedScanFormat,
        ScanSettings, import_pointers, import_scan,
    },
    parse_address,
};
use clap::{Args, Subcommand};
use serde_json::json;
use std::{
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Subcommand)]
pub(crate) enum ImportCommand {
    /// 仅查看指定 .PTR 或 ADDRESSES.* 文件头
    Inspect { file: PathBuf },
    /// 复核明确指定的 .PTR 分片，可另存为新 .ceptr 文件
    Pointers(Pointers),
    /// 按历史快照核对 ADDRESSES.* 与 MEMORY.*，可另存为新 .cescan 文件
    Scan(Scan),
}

#[derive(Args)]
struct Migration {
    #[command(flatten)]
    image: ImageArgs,
    /// 新文件路径，不覆盖任何文件。扫描会话包含完整快照
    #[arg(long)]
    save: Option<PathBuf>,
    /// 最多预览多少条结果，0 至 1000。保存仍包含全部结果
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(..=1000))]
    limit: u16,
}

#[derive(Args)]
pub(crate) struct Pointers {
    #[command(flatten)]
    common: Migration,
    /// 原版 .PTR 主文件
    header: PathBuf,
    /// 同目录的 .PTR.results.* 分片，可重复指定。不会自动读取其他分片
    #[arg(long, required = true)]
    part: Vec<PathBuf>,
    /// 快照内的目标地址（十六进制）
    #[arg(long, value_parser = parse_address)]
    target: u64,
    /// 指针宽度，4 或 8 字节
    #[arg(long)]
    pointer_width: usize,
    /// 允许使用原文件内保存的非零模块基址
    #[arg(long)]
    use_saved_bases: bool,
    /// 按序号指定实际模块基址，可重复，如 --module-base 0=400000
    #[arg(long)]
    module_base: Vec<ModuleBase>,
}

#[derive(Args)]
pub(crate) struct Scan {
    #[command(flatten)]
    common: Migration,
    /// 原版 ADDRESSES.* 文件
    addresses: PathBuf,
    /// 同目录同后缀 MEMORY.* 文件
    memory: PathBuf,
    /// 写出文件的 CE 程序地址宽度，4 或 8 字节
    #[arg(long)]
    address_width: usize,
    /// 单一数值类型，如 u32、i64、f32、f64
    #[arg(long = "type")]
    kind: Kind,
    /// 仅 REGION 必填，按绝对地址的字节倍数重新选取区域内候选
    #[arg(long)]
    region_align: Option<u32>,
}

fn select(path: &Path) -> Result<LegacyFile> {
    LegacyFile::select(path).with_context(|| format!("打开所选文件 {}", path.display()))
}

pub(crate) fn run(command: &ImportCommand) -> Result<Output> {
    match command {
        ImportCommand::Inspect { file } => inspect(file),
        ImportCommand::Pointers(args) => pointers(args),
        ImportCommand::Scan(args) => scan(args),
    }
}

fn inspect(path: &Path) -> Result<Output> {
    let file = select(path)?;
    match LegacyHeader::inspect(&file)? {
        LegacyHeader::Pointers(header) => {
            let mut plain = format!(
                "PTR v{}，最大 {} 层，每条 {} 字节，{} 个模块\n",
                header.version,
                header.depth,
                header.entry_size,
                header.modules.len()
            );
            if let Some(layout) = &header.compressed {
                writeln!(
                    plain,
                    "位压缩，四字节对齐 {}，原始固定偏移 {:?}",
                    layout.aligned, layout.fixed
                )?;
            } else {
                plain.push_str("未压缩\n");
            }
            if let Some(base) = header.base_range_start {
                writeln!(plain, "原扫描基址范围起点 {base:X}")?;
            }
            for (index, module) in header.modules.iter().enumerate() {
                writeln!(
                    plain,
                    "#{index}  {:X}  {}",
                    module.base,
                    terminal_field(&module.name)
                )?;
            }
            Ok(Output::new(
                plain,
                json!({"format": "PTR", "header": header}),
            ))
        }
        LegacyHeader::Scan(format) => {
            let label = match format {
                SavedScanFormat::Normal => "NORMAL，单一类型地址列表需要另选 MEMORY.* 和原始类型",
                SavedScanFormat::Region => "REGION，需要 64 位区域表、MEMORY.* 和新候选对齐值",
            };
            Ok(Output::new(
                format!("{label}\n"),
                json!({"format":format,"bytes":file.size()}),
            ))
        }
    }
}

fn pointers(args: &Pointers) -> Result<Output> {
    ensure!(args.part.len() <= MAX_PARTS, "最多选取 {MAX_PARTS} 个分片");
    let header = select(&args.header)?;
    let parts = args
        .part
        .iter()
        .map(|part| select(part))
        .collect::<Result<Vec<_>>>()?;
    let progress = Progress::default();
    let common = &args.common;
    let source = select(&common.image.input)?;
    let image = source.snapshot(common.image.base, &progress)?;
    let result = import_pointers(
        &image,
        &header,
        &parts,
        &PointerSettings {
            target: args.target,
            pointer_width: args.pointer_width,
            use_saved_bases: args.use_saved_bases,
            module_bases: args.module_base.clone(),
        },
        &progress,
    )?;
    let paths = &result.set.results.paths;
    let count = paths.len();
    let mut plain = format!(
        "已核验所选 {} 个分片中的 {} 条链，保留 {count} 条，排除 {} 条\n",
        parts.len(),
        result.total,
        result.total - count
    );
    let preview = &paths[..count.min(usize::from(common.limit))];
    for path in preview {
        writeln!(plain, "{path}")?;
    }
    source.verify()?;
    if let Some(path) = &common.save {
        result.set.save(path, false)?;
        writeln!(
            plain,
            "已另存指针结果 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "format":"PTR", "version":result.header.version,
            "compressed":result.header.compressed.is_some(), "parts":parts.len(),
            "input_count": result.total, "count":count, "rejected":result.total-count,
            "target":args.target, "pointer_width":args.pointer_width, "preview": preview,
            "saved":common.save.as_ref().map(|p| p.to_string_lossy())
        }),
    ))
}

fn scan(args: &Scan) -> Result<Output> {
    let addresses = select(&args.addresses)?;
    let memory = select(&args.memory)?;
    let progress = Progress::default();
    let common = &args.common;
    let source = select(&common.image.input)?;
    let image = source.snapshot(common.image.base, &progress)?;
    let result = import_scan(
        &image,
        &addresses,
        &memory,
        ScanSettings {
            address_width: args.address_width,
            kind: args.kind,
            region_alignment: args.region_align,
        },
        &progress,
    )?;
    let count = result.search.len();
    let mut plain = format!(
        "已核对 {} 字节，得到 {count} 个 {} 候选\n",
        result.verified_bytes, args.kind
    );
    if result.regions != 0 {
        writeln!(
            plain,
            "从 {} 个独立区域按指定对齐重新选取候选",
            result.regions
        )?;
    }
    let mut preview = Vec::new();
    for index in 0..count.min(usize::from(common.limit)) {
        let hit = result.search.hit(index).context("无法读取候选地址")?;
        let bytes = image.read(hit.address, hit.ty.width())?;
        let value = hit.ty.format(bytes, false)?;
        writeln!(plain, "{}  {value}", hex_address(hit.address))?;
        preview.push(json!({"address":hit.address, "value":value, "bytes":bytes}));
    }
    source.verify()?;
    if let Some(path) = &common.save {
        result.search.save(path, false)?;
        writeln!(
            plain,
            "已另存扫描会话（含完整快照） {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "format":result.format, "count": count, "verified_bytes":result.verified_bytes,
            "regions":result.regions, "address_width":args.address_width, "type":args.kind.to_string(),
            "region_alignment":args.region_align, "preview":preview,
            "saved":common.save.as_ref().map(|p| p.to_string_lossy())
        }),
    ))
}
