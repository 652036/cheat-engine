use super::*;
use crate::terminal_field;
use anyhow::{Context, ensure};
use ce_core::{
    FieldMatch, MAX_STRUCTURE_SAMPLES, StructureImport, StructureLayout, parse_address,
    resolve_structure,
};

#[derive(clap::Args)]
pub(crate) struct Compare {
    #[command(flatten)]
    image: ImageArgs,
    /// 按顺序比较的样本基址，十六进制，可重复，也可用逗号分隔
    #[arg(long = "at", value_parser = parse_address, required = true, value_delimiter = ',')]
    samples: Vec<u64>,
    /// 选用已有 CSX 或 CT 内嵌布局；省略时按样本推测
    #[arg(long, conflicts_with = "length")]
    layout: Option<PathBuf>,
    /// 结构编号从 1 开始，文件含多个布局时必须指定
    #[arg(long, requires = "layout", value_parser = clap::value_parser!(u32).range(1..))]
    layout_index: Option<u32>,
    /// 自动推测布局的范围，十进制字节数，默认为 64
    #[arg(long)]
    length: Option<usize>,
    /// 仅列出值不一致或无法读取的字段
    #[arg(long)]
    changed: bool,
    /// 指定逐层展开的字段编号，从 1 开始，逗号分隔，最多 16 层
    #[arg(long,requires = "layout",value_delimiter=',',value_parser=clap::value_parser!(u32).range(1..=256))]
    expand: Vec<u32>,
    /// 把推测结果或源文件中全部支持的布局写入新 CSX 文件
    #[arg(long)]
    save_layout: Option<PathBuf>,
}

pub(super) fn compare(args: &Compare) -> Result<Output> {
    ensure!(
        args.samples.len() <= MAX_STRUCTURE_SAMPLES,
        "最多比较 {MAX_STRUCTURE_SAMPLES} 个样本"
    );
    ensure!(
        !args.changed || args.samples.len() >= 2,
        "需要至少两个样本才能筛选差异"
    );
    let image = args.image.load()?;
    let (import, root) = if let Some(path) = &args.layout {
        let import = StructureLayout::load(path)?;
        ensure!(!import.layouts.is_empty(), "未找到可用的结构布局");
        ensure!(
            import.layouts.len() == 1 || args.layout_index.is_some(),
            "请用 --layout-index 指定 1 至 {} 之间的布局编号",
            import.layouts.len()
        );
        let index = args.layout_index.unwrap_or(1) as usize - 1;
        ensure!(index < import.layouts.len(), "结构编号超出范围");
        (import, index)
    } else {
        (
            StructureImport {
                layouts: vec![StructureLayout::suggest(
                    &image,
                    &args.samples,
                    args.length.unwrap_or(64),
                )?],
                warnings: vec!["字段由样本推测，请根据原始数据校对。".to_owned()],
                ..StructureImport::default()
            },
            0,
        )
    };
    let path: Vec<_> = args
        .expand
        .iter()
        .map(|index| *index as usize - 1)
        .collect();
    let resolved = resolve_structure(&import.layouts, root, &image, &args.samples, &path)?;
    let layout = resolved.layout;
    let rows = layout.compare(&image, &resolved.bases)?;
    let mut output = Vec::new();
    let mut plain = String::new();
    for warning in &import.warnings {
        writeln!(plain, "提示　{}", terminal_field(warning))?;
    }
    writeln!(
        plain,
        "{} · {} 个字段",
        terminal_field(&layout.name),
        layout.fields.len()
    )?;
    write!(plain, "编号\t字段\t偏移\t类型\t比较")?;
    for &base in &resolved.bases {
        write!(plain, "\t{}", hex_address(base))?;
    }
    plain.push('\n');
    for (index, row) in rows.iter().enumerate() {
        if args.changed && row.state == FieldMatch::Same {
            continue;
        }
        let field = &layout.fields[index];
        let mut encoded = json!(row);
        encoded["index"] = json!(index + 1);
        encoded["reference"] = reference_schema(field);
        output.push(encoded);
        let kind = if let Some(reference) = &field.reference {
            let label = if reference.nested { "内嵌" } else { "指针" };
            format!(
                "{label} → {}",
                terminal_field(reference.name().unwrap_or("未指定目标"))
            )
        } else {
            row.kind.clone()
        };
        let state = match row.state {
            FieldMatch::Same => "一致",
            FieldMatch::Different => "不同",
            FieldMatch::Unreadable => "无法读取",
        };
        let name = row.samples.first().context("缺少结构样本")?.name.as_str();
        let sign = if row.offset < 0 { '-' } else { '+' };
        write!(
            plain,
            "{}\t{}\t{sign}{:X}\t{}\t{state}",
            index + 1,
            terminal_field(name),
            row.offset.unsigned_abs(),
            kind
        )?;
        for value in &row.samples {
            let text = value.value.as_ref().or(value.error.as_ref());
            write!(
                plain,
                "\t{}",
                terminal_field(text.map_or("—", String::as_str))
            )?;
        }
        plain.push('\n');
    }
    if let Some(out) = &args.save_layout {
        import.save(out, false)?;
        writeln!(plain, "已保存 {} 个结构布局", import.layouts.len())?;
    }
    Ok(Output::new(
        plain,
        json!({
            "name":layout.name,"samples":resolved.bases,"fields":output,"field_count":layout.fields.len(),
            "inferred":args.layout.is_none(), "warnings":import.warnings,
            "layout_index":root+1,"layout_count":import.layouts.len(),"expand":args.expand,
            "root_samples":args.samples
        }),
    ))
}
