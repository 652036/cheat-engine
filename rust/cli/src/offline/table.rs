use super::*;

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
    if entry.unresolved_type() || ty.width() <= VALUE_PREVIEW_BYTES {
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
    ensure!(
        !ce_core::same_destination(&args.save.out, &args.table.table)?,
        "不能将快照写入源 CT 文件"
    );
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
