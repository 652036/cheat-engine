use super::*;
use anyhow::{Context, ensure};
use ce_core::{MAX_BINARY_SYMBOLS, inspect_binary, inspect_symbols};

#[derive(clap::Args)]
pub(crate) struct Symbols {
    input: PathBuf,
    /// 名称应包含的子串，区分大小写
    #[arg(long, default_value = "")]
    filter: String,
    /// 最多显示的符号数
    #[arg(long, default_value_t = 100)]
    limit: usize,
}

#[derive(clap::Args)]
pub(crate) struct Section {
    input: PathBuf,
    /// 使用精确节区名称，重名时请改用编号
    #[arg(long, required_unless_present = "index", conflicts_with = "index")]
    name: Option<String>,
    /// 采用 analyze binary 返回顺序，编号从 0 开始
    #[arg(long)]
    index: Option<usize>,
    /// 存入新的原始字节文件
    #[arg(long)]
    out: PathBuf,
}

pub(super) fn symbols(args: &Symbols) -> Result<Output> {
    ensure!(
        args.limit <= MAX_BINARY_SYMBOLS,
        "最多列出 {MAX_BINARY_SYMBOLS} 个符号"
    );
    let image = Snapshot::load(&args.input, 0)?;
    let mut symbols = inspect_symbols(image.bytes())?;
    symbols
        .entries
        .retain(|entry| entry.name.contains(&args.filter));
    let matches = symbols.entries.len();
    symbols.entries.truncate(args.limit);
    let mut plain = format!("匹配 {matches} 项，显示 {} 项\n", symbols.entries.len());
    if symbols.truncated {
        plain.push_str("符号表已达到解析上限，部分符号未列出。\n");
    }
    if symbols.omitted_names > 0 {
        writeln!(
            plain,
            "已略过 {} 个缺少有效名称的符号。",
            symbols.omitted_names
        )?;
    }
    plain.push_str("虚拟地址\t文件偏移\t字节数\t类型\t名称\n");
    for symbol in &symbols.entries {
        let offset = symbol
            .file_offset
            .map_or_else(|| "—".to_owned(), hex_address);
        writeln!(
            plain,
            "{}\t{offset}\t{}\t{}\t{}",
            hex_address(symbol.address),
            symbol.size,
            symbol.kind,
            symbol.name
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "matched":matches, "symbols":symbols.entries, "omitted_names":symbols.omitted_names,
            "truncated":symbols.truncated, "limited":matches>args.limit
        }),
    ))
}

pub(super) fn section(args: &Section) -> Result<Output> {
    let source = Snapshot::load(&args.input, 0)?;
    let info = inspect_binary(source.bytes())?;
    let selected = if let Some(name) = &args.name {
        let mut matching = info.sections.iter().filter(|item| item.name == *name);
        let section = matching.next().context("没有此名称的节区")?;
        ensure!(matching.next().is_none(), "节区名称重复，请使用 --index");
        section
    } else {
        let index = args.index.context("未指定节区编号")?;
        info.sections.get(index).context("节区编号超出范围")?
    };
    let section = selected.snapshot(source.bytes())?;
    section.save(&args.out, false)?;
    Ok(Output::new(
        format!(
            "已导出 {} · {} 字节，扫描时使用 --base {:X}\n",
            selected.name,
            section.len(),
            section.base()
        ),
        json!({
            "name":selected.name,"base":section.base(),"length":section.len(),
            "file_offset":selected.file_offset,"output":args.out.to_string_lossy()
        }),
    ))
}
#[derive(clap::Args)]
pub(crate) struct Map {
    input: PathBuf,
    /// 十六进制虚拟地址
    #[arg(long, required_unless_present = "offset", conflicts_with = "offset", value_parser=ce_core::parse_address)]
    address: Option<u64>,
    /// 十六进制文件偏移
    #[arg(long, value_parser=ce_core::parse_address)]
    offset: Option<u64>,
}

pub(super) fn map(args: &Map) -> Result<Output> {
    let info = ce_core::inspect_binary_file(&args.input)?;
    let (address, offset) = if let Some(address) = args.address {
        (address, info.offset_for_address(address)?)
    } else {
        let offset = args.offset.context("未填写文件偏移")?;
        (info.address_for_offset(offset)?, offset)
    };
    let sections: Vec<_> = info
        .sections
        .iter()
        .filter(|section| section.mapped && section.offset_for_address(address) == Some(offset))
        .map(|section| section.name.as_str())
        .collect();
    Ok(Output::new(
        format!(
            "虚拟地址 {} · 文件偏移 {} · {}\n",
            hex_address(address),
            hex_address(offset),
            sections.join(" / ")
        ),
        json!({"address":address,"file_offset":offset,"sections":sections}),
    ))
}
