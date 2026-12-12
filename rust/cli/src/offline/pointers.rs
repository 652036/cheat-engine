use super::*;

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
    /// 指针链最少包含的偏移个数
    #[arg(long, default_value_t = 1)]
    min_depth: usize,
    /// 允许偏移为负，绝对值仍受 --max-offset 限制
    #[arg(long)]
    negative_offsets: bool,
    /// 排除值为零的指针
    #[arg(long)]
    skip_null: bool,
    /// 根指针所在地址的下限（含，十六进制）
    #[arg(long,value_parser=parse_address)]
    root_start: Option<u64>,
    /// 根指针所在地址的上限（含，十六进制）
    #[arg(long,value_parser=parse_address)]
    root_end: Option<u64>,
    /// 指定末尾偏移，按解引用顺序填写十六进制值，如 +18,-4
    #[arg(long,value_delimiter=',',allow_hyphen_values=true,value_parser=parse_address_offset)]
    ending_offsets: Vec<i64>,
    /// 对已有 .ceptr 路径重新求值，替代新搜索
    #[arg(long,conflicts_with_all=["pointer_width","max_depth","max_offset","align","max_results","min_depth","negative_offsets","skip_null","root_start","root_end","ending_offsets"])]
    load_paths: Option<PathBuf>,
    /// 保存最终复核后的 .ceptr 路径
    #[arg(long)]
    save_paths: Option<PathBuf>,
    /// 允许替换现有 .ceptr 文件
    #[arg(long, requires = "save_paths")]
    overwrite_paths: bool,
    /// 载入或复核时按新快照基址平移路径根地址
    #[arg(long)]
    rebase_roots: bool,
    /// 复核快照的基址（默认沿用第一份快照基址）
    #[arg(long,requires="recheck",value_parser=parse_address)]
    recheck_base: Option<u64>,
}

pub fn pointers(args: &PointerArgs) -> Result<Output> {
    ensure!(
        !args.rebase_roots || args.recheck.is_some() || args.load_paths.is_some(),
        "--rebase-roots 需要配合 --recheck 或 --load-paths"
    );
    if let Some(output) = &args.save_paths {
        for input in std::iter::once(&args.image.input).chain(&args.recheck) {
            ensure!(
                !ce_core::same_destination(output, input)?,
                "不能用指针结果覆盖扫描或复核快照"
            );
        }
    }
    let image = args.image.load()?;
    let result = if let Some(path) = &args.load_paths {
        PointerSet::load(path)?.recheck(
            &image,
            args.target,
            args.rebase_roots,
            &Progress::default(),
        )?
    } else {
        let options = PointerOptions {
            pointer_width: args.pointer_width,
            max_depth: args.max_depth,
            max_offset: args.max_offset,
            alignment: args.align,
            max_results: args.max_results,
        };
        let filters = PointerConstraints {
            min_depth: args.min_depth,
            negative_offsets: args.negative_offsets,
            skip_null: args.skip_null,
            root_start: args.root_start,
            root_end: args.root_end,
            ending_offsets: args.ending_offsets.clone(),
        };
        let matches = scan_pointers_with(
            &image,
            args.target,
            &options,
            &filters,
            &Progress::default(),
        )?;
        PointerSet::new(&image, args.target, args.pointer_width, matches)?
    };
    let mut plain = format!("找到 {} 条指针链\n", result.results.paths.len());
    let checked = if let Some(path) = &args.recheck {
        let other = load(path, args.recheck_base.unwrap_or(image.base()))?;
        let set = result.recheck(
            &other,
            args.recheck_target.unwrap_or(args.target),
            args.rebase_roots,
            &Progress::default(),
        )?;
        writeln!(plain, "复核后保留 {} 条指针链", set.results.paths.len())?;
        Some(set)
    } else {
        None
    };
    let final_set = checked.as_ref().unwrap_or(&result);
    for path in &final_set.results.paths {
        writeln!(plain, "{path}")?;
    }
    if result.results.truncated {
        writeln!(plain, "已达到搜索或输出上限。")?;
    }
    if let Some(path) = &args.save_paths {
        final_set.save(path, args.overwrite_paths)?;
        writeln!(
            plain,
            "已保存路径 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    Ok(Output::new(
        plain,
        json!({
            "paths":result.results.paths, "truncated":result.results.truncated,
            "rechecked":checked.as_ref().map(|set|&set.results.paths),
            "source_base":final_set.source_base,"target":final_set.target,"pointer_width":final_set.pointer_width,
            "saved_paths":args.save_paths.as_deref().map(display_path)
        }),
    ))
}
