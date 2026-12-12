use super::*;

pub(super) fn list(import: TableImport, find: Option<&str>, limit: usize) -> Result<Output> {
    let mut report = String::new();
    let mut rows = Vec::new();
    let mut pending: Vec<(&TableEntry, usize, Option<u64>)> = import
        .table
        .entries
        .iter()
        .rev()
        .map(|r| (r, 0, None))
        .collect();
    let filter = find.unwrap_or_default().to_lowercase();
    let mut count = 0;
    while let Some((entry, depth, parent)) = pending.pop() {
        pending.extend(
            entry
                .children
                .iter()
                .rev()
                .map(|child| (child, depth + 1, Some(entry.id))),
        );
        let address = entry
            .address
            .as_ref()
            .map(Address::expression)
            .unwrap_or_default();
        if !filter.is_empty()
            && !entry.description.to_lowercase().contains(&filter)
            && !address.to_lowercase().contains(&filter)
            && !entry
                .metadata
                .custom_name
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(&filter))
        {
            continue;
        }
        count += 1;
        if rows.len() >= limit {
            continue;
        }
        let ty = if entry.metadata.unresolved_code_page {
            "未指定代码页".into()
        } else {
            entry
                .value_type
                .map_or_else(|| "group".to_owned(), |v| v.kind().to_string())
        };
        writeln!(
            report,
            "{}#{}  {}  {}  {}{}",
            "  ".repeat(depth),
            entry.id,
            terminal_field(&entry.description),
            terminal_field(&address),
            if entry.unresolved_custom() {
                "自定义 · 待绑定"
            } else {
                &ty
            },
            entry
                .metadata
                .custom_name
                .as_deref()
                .map(|name| format!(" · {}", terminal_field(name)))
                .unwrap_or_default(),
        )?;
        rows.push(json!({"id":entry.id,"depth":depth,"parent":parent,"description":entry.description,"address":address,"type":ty,
            "hex":entry.show_hex,"binary":entry.show_binary,"len":entry.value_type.map(ValueType::len),
            "bit_start":entry.value_type.map(ValueType::bit_start),"metadata":entry.metadata}));
    }
    writeln!(report, "共 {count} 项，显示 {} 项", rows.len())?;
    let mut symbols = BTreeMap::new();
    for (name, value) in &import.table.symbols {
        let expr = value.expression();
        writeln!(
            report,
            "符号　{}={}",
            terminal_field(name),
            terminal_field(&expr)
        )?;
        symbols.insert(name, expr);
    }
    let structures: Vec<_> = import
        .table
        .structures
        .iter()
        .map(|layout| &layout.name)
        .collect();
    if !structures.is_empty() {
        writeln!(report, "内嵌结构　{} 项", structures.len())?;
    }
    if !import.table.comments.is_empty() {
        writeln!(report, "注释　{}", terminal_field(&import.table.comments))?;
    }
    append_warnings(&mut report, &import.warnings)?;
    Ok(Output::new(
        report,
        json!({"entries":rows,"total":count,"symbols":symbols,"structures":structures,"comments":import.table.comments,"warnings":import.warnings}),
    ))
}
