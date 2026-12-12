use super::*;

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
