use super::*;
use ce_core::DumpFile;

#[derive(clap::Args)]
pub(crate) struct Extract {
    /// Windows Minidump 或 ELF Core 路径
    input: PathBuf,
    /// 段编号，从 0 开始
    index: usize,
    /// 段内偏移，十六进制
    #[arg(long, default_value = "0", value_parser = ce_core::parse_address)]
    offset: u64,
    /// 导出长度，十进制字节数；省略时从偏移读到段尾
    #[arg(long)]
    length: Option<u64>,
    /// 写入新的原始字节文件
    #[arg(long)]
    out: PathBuf,
}

pub(super) fn regions(input: &std::path::Path) -> Result<Output> {
    let dump = DumpFile::open(input)?;
    let mut plain = format!(
        "{} · {} 段\n编号\t虚拟基址\t捕获字节\t映射长度\t文件偏移\t权限\n",
        dump.kind().label(),
        dump.regions().len()
    );
    for (id, segment) in dump.regions().iter().enumerate() {
        writeln!(
            plain,
            "{id}\t{}\t{}\t{}\t{}\t{}",
            hex_address(segment.base),
            segment.len,
            segment.mapped_len,
            hex_address(segment.file_offset),
            segment.protection()
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "kind":dump.kind(), "size":dump.file_size(), "regions":dump.regions()
        }),
    ))
}

pub(super) fn extract(args: &Extract) -> Result<Output> {
    let dump = DumpFile::open(&args.input)?;
    let segment = dump.descriptor(args.index)?;
    let length = args
        .length
        .unwrap_or_else(|| segment.len.saturating_sub(args.offset));
    let image = dump.range(args.index, args.offset, length)?;
    image.save(&args.out, false)?;
    Ok(Output::new(
        format!(
            "已导出第 {} 段的 {} 字节，扫描时使用 --base {:X}\n",
            args.index,
            image.len(),
            image.base()
        ),
        json!({
            "index":args.index, "base":image.base(), "length":image.len(), "offset":args.offset,
            "output":args.out.to_string_lossy()
        }),
    ))
}

#[derive(clap::Args)]
pub(crate) struct Scan {
    /// 用户提供的 Windows Minidump 或 ELF Core 文件
    input: PathBuf,
    /// 单类型精确查找值，支持文本和带通配符的字节模式
    #[arg(allow_negative_numbers = true)]
    value: String,
    /// 按目录顺序扫描所有有数据的内存段
    #[arg(long, required_unless_present = "regions", conflicts_with = "regions")]
    all: bool,
    /// 只扫描指定段，编号从 0 开始，可重复指定或逗号分隔
    #[arg(long = "region", value_delimiter = ',')]
    regions: Vec<usize>,
    /// u8、i32、f32、utf8、utf16、gbk、bytes 等
    #[arg(long = "type", default_value = "u32")]
    kind: ce_core::Kind,
    /// 以十六进制解释数值，浮点数输入位模式
    #[arg(long)]
    hex: bool,
    /// 文本匹配忽略大小写
    #[arg(long)]
    ignore_case: bool,
    /// 十六进制起始虚拟地址，包含该字节
    #[arg(long,value_parser=ce_core::parse_address)]
    start: Option<u64>,
    /// 十六进制末尾虚拟地址，匹配的每个字节均须在范围内
    #[arg(long,value_parser=ce_core::parse_address)]
    end: Option<u64>,
    /// 命中的虚拟地址必须是该十进制值的倍数
    #[arg(long, default_value_t = 1)]
    align: u64,
    /// 仅保留前多少条，最高 100000；0 表示只统计总数
    #[arg(long, default_value_t = 1000)]
    limit: usize,
}

pub(super) fn scan(args: &Scan) -> Result<Output> {
    let query = ce_core::Query {
        kind: args.kind,
        value: args.value.clone(),
        hex: args.hex,
        case_sensitive: !args.ignore_case,
        ..Default::default()
    };
    let options = ce_core::DumpScanOptions {
        regions: args.regions.clone(),
        start: args.start,
        end: args.end,
        alignment: args.align,
        limit: args.limit,
    };
    let dump = DumpFile::open(&args.input)?;
    let result = dump.scan(&query, &options, &ce_core::DumpScanProgress::default())?;
    let mut plain = format!(
        "已查找 {} 个内存段，共 {} 条命中，显示 {} 条\n",
        result.regions_scanned,
        result.count,
        result.hits.len()
    );
    if !result.hits.is_empty() {
        plain.push_str("段号\t虚拟地址\t段内偏移\t值\n");
    }
    for hit in &result.hits {
        let suffix = if hit.value_truncated {
            " …（前 64 字节）"
        } else {
            ""
        };
        writeln!(
            plain,
            "{}\t{}\t{}\t{}{suffix}",
            hit.region,
            hex_address(hit.address),
            hex_address(hit.offset),
            crate::terminal_field(&hit.value)
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "type":query.kind.to_string(),"width":result.width,"count":result.count,
            "regions_scanned":result.regions_scanned,"results":result.hits,"truncated":result.truncated,
        }),
    ))
}
