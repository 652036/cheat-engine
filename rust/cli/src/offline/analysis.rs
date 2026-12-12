use super::*;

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
        /// `字段名:十六进制偏移:类型[:长度]`，可重复使用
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
        "custom_name": field.custom_name,
        "reference": crate::inspect::reference_schema(field),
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
        [name, offset, kind] => (*name, *offset, kind.parse()?, 0),
        [name, offset, kind, scale] if kind.parse::<ce_core::NumericFormat>().is_ok() => {
            (*name, *offset, format!("{kind}:{scale}").parse()?, 0)
        }
        [name, offset, kind, length] => (
            *name,
            *offset,
            kind.parse()?,
            length.parse().context("字段长度无效")?,
        ),
        _ => bail!("字段应采用 名称:偏移:类型[:长度] 格式"),
    };
    ensure!(!name.trim().is_empty(), "字段名不能为空");
    Ok(StructureField {
        reference: None,
        custom_name: None,
        name: name.into(),
        offset: parse_address_offset(offset)?,
        value_type: ValueType::new(kind, length)?,
        show_hex: false,
    })
}
