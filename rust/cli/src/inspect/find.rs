use super::*;
use ce_core::{FindOptions, Kind, Pattern, Progress, find_pattern, parse_address};

#[derive(clap::Args)]
pub(crate) struct Find {
    #[command(flatten)]
    image: ImageArgs,
    /// 搜索内容；字节模式支持 ??、A? 和 ?F
    pattern: String,
    /// 模式类型，默认 bytes，可用 utf8、utf16、gbk、gb18030、big5、windows-1252、shift_jis、group 或数值类型
    #[arg(long = "type", default_value = "bytes")]
    kind: Kind,
    /// 搜索起点（十六进制），默认从头开始，反向则从末尾开始
    #[arg(long, value_parser = parse_address)]
    from: Option<u64>,
    /// 向低地址查找
    #[arg(long)]
    backwards: bool,
    /// 到达边界后折返另一端，最多绕行一周
    #[arg(long)]
    wrap: bool,
    /// 忽略起点本身
    #[arg(long, requires = "from")]
    skip_current: bool,
    /// 文本不区分大小写
    #[arg(long)]
    ignore_case: bool,
}

pub(super) fn find(args: &Find) -> Result<Output> {
    let pattern = Pattern::parse(args.kind, &args.pattern, !args.ignore_case)?;
    let options = FindOptions {
        start: args.from,
        backwards: args.backwards,
        wrap: args.wrap,
        skip_current: args.skip_current,
    };
    let hit = find_pattern(&args.image.load()?, &pattern, options, &Progress::default())?;
    let plain = match hit {
        Some(row) => format!(
            "{}\t{} 字节{}\n",
            hex_address(row.address),
            row.length,
            if row.wrapped { "（已回绕）" } else { "" }
        ),
        None => "未匹配\n".to_owned(),
    };
    Ok(Output::new(plain, json!({"match":hit})))
}
