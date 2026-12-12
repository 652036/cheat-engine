use super::*;

pub(super) fn report(
    args: &ScanArgs,
    scan: &Search,
    rounds: Vec<Value>,
    outputs: selection::Outputs,
    workspace: Option<Value>,
) -> Result<Output> {
    let selected = outputs.rows.len();
    let displayed = selected.min(args.limit as usize);
    let mut rows = Vec::with_capacity(displayed);
    let mut plain = format!("第 {} 轮扫描，{} 项匹配\n", scan.round(), scan.len());
    for index in outputs.rows.iter().take(displayed) {
        let hit = scan.hit(index).context("扫描结果索引无效")?;
        let bytes = outputs.image.read(hit.address, hit.ty.width())?;
        let (value, truncated) = value_preview(hit.ty, bytes, args.formatting.hex);
        let kind = hit.ty.kind();
        let visible = terminal_field(&value);
        let address = hex_address(hit.address);
        if kind == Kind::Bits {
            writeln!(plain, "{address}:{}  {visible}", hit.ty.bit_start())?;
        } else if scan.single_type().is_none() {
            writeln!(plain, "{address}  {kind}  {visible}")?;
        } else {
            writeln!(plain, "{address}  {visible}")?;
        }
        let mut row = value_row(hit.address, &value);
        row["row"] = json!(index + 1);
        row["type"] = json!(kind.to_string());
        row["width"] = json!(hit.ty.width());
        if kind == Kind::Bits {
            row["bit_start"] = json!(hit.ty.bit_start());
            row["bits"] = json!(hit.ty.len());
        }
        row["value_truncated"] = json!(truncated);
        rows.push(row);
    }
    if displayed < selected {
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
    if let Some(path) = &args.advanced.documents.save_workspace {
        writeln!(
            plain,
            "已保存工作区 {}，内含当前、历史和参照快照的原始字节。",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    if let Some(path) = &args.advanced.documents.save_reference {
        writeln!(
            plain,
            "已另存参照 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    let extra = &args.advanced.selection;
    if let Some(path) = &extra.out {
        writeln!(
            plain,
            "已另存修改后的快照 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    if let Some(path) = &extra.export_csv {
        writeln!(
            plain,
            "已导出 {selected} 行至 {}",
            terminal_field(&path.to_string_lossy())
        )?;
    }
    let type_name = match scan.family() {
        SearchFamily::Single(kind) => kind.to_string(),
        SearchFamily::Numeric => "all".into(),
        SearchFamily::BitOffsets => "bits".into(),
        SearchFamily::TextEncodings => "text".into(),
    };
    Ok(Output::new(
        plain,
        json!({
            "workspace":workspace,"saved_workspace":args.advanced.documents.save_workspace.as_deref().map(display_path),
            "rounds":rounds,"count":scan.len(),"selected":selected,"type":type_name,
            "width":scan.single_type().map(ValueType::width),"results":rows,"truncated":displayed<selected,
            "saved_session":args.save_session.as_deref().map(display_path),
            "csv":extra.export_csv.as_deref().map(display_path),
            "output":extra.out.as_deref().map(display_path),"changed":outputs.edits,
        }),
    ))
}
