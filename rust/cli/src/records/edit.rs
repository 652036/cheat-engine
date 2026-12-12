use super::*;

#[derive(Args)]
pub(crate) struct Add {
    /// 已有 CT。省略则从空表开始
    #[arg(long)]
    table: Option<PathBuf>,
    /// 目标父条目编号
    #[arg(long)]
    parent: Option<u64>,
    #[command(flatten)]
    fields: Fields,
    #[command(flatten)]
    output: Destination,
}

#[derive(Args)]
pub(crate) struct Edit {
    table: PathBuf,
    /// 要修改的条目编号
    id: u64,
    #[command(flatten)]
    fields: Fields,
    #[command(flatten)]
    output: Destination,
}

#[derive(Args)]
struct Fields {
    /// 条目描述
    #[arg(long)]
    name: Option<String>,
    /// 地址表达式，可包含模块名、自定义符号、括号指针及父级偏移
    #[arg(long, allow_hyphen_values = true)]
    address: Option<Address>,
    /// 类型，如 u32、i16、utf8、bits、bytes、group、u16be 或 i32le:2。新增默认 u32
    #[arg(long = "type")]
    kind: Option<Kind>,
    /// 自定义类型的 CE 标签，仅保存名称，不能代替 --type 数值格式
    #[arg(long)]
    custom_name: Option<String>,
    /// 字节数、UTF-16 编码单元数或位数
    #[arg(long)]
    len: Option<usize>,
    #[arg(long,value_parser=clap::value_parser!(u8).range(..=7))]
    bit_start: Option<u8>,
    /// 使用十六进制显示及输入
    #[arg(long,conflicts_with_all=["binary","decimal"])]
    hex: bool,
    /// 位字段使用二进制
    #[arg(long, conflicts_with = "decimal")]
    binary: bool,
    /// 取消十六进制或二进制显示
    #[arg(long)]
    decimal: bool,
    /// CE TColor 六位十六进制 BBGGRR，default 清除颜色
    #[arg(long)]
    color: Option<String>,
    /// 字符串是否使用零结尾
    #[arg(long,action=clap::ArgAction::Set)]
    zero_terminate: Option<bool>,
    /// 替换下拉列表。可重复使用 --item 值:名称
    #[arg(long)]
    item: Vec<String>,
    /// 下拉列表只允许已定义的可选值
    #[arg(long, requires = "item")]
    read_only: bool,
    /// 当前值只显示匹配的下拉名称
    #[arg(long, requires = "item")]
    description_only: bool,
    /// 链接至描述唯一且定义下拉列表的条目
    #[arg(long, conflicts_with = "item")]
    link: Option<String>,
    /// 移除已有列表或链接
    #[arg(long,conflicts_with_all=["item","link"])]
    clear_list: bool,
    /// 定义 Ctrl+Alt 组合，例如 H=toggle 或 A=add:5。不会主动执行
    #[arg(long)]
    hotkey: Vec<String>,
    /// 先移除条目原有的所有热键
    #[arg(long)]
    clear_hotkeys: bool,
    /// 导入后默认折叠该条目的子项
    #[arg(long,action=clap::ArgAction::Set)]
    collapsed: Option<bool>,
}

impl Add {
    pub(super) fn run(&self) -> Result<Output> {
        let mut import = self
            .table
            .as_deref()
            .map(Table::load)
            .transpose()?
            .unwrap_or_default();
        let mut entry = TableEntry::default();
        if self.fields.kind != Some(Kind::Group) {
            entry.value_type = Some(ValueType::new(Kind::U32, 1)?);
        }
        self.fields.apply(&mut entry)?;
        let added = import.table.append_records(self.parent, vec![entry])?;
        import.table.dropdown(added[0])?;
        save(import, &self.output, &added)
    }
}

impl Edit {
    pub(super) fn run(&self) -> Result<Output> {
        let mut import = Table::load(&self.table)?;
        let mut row = import
            .table
            .entry(self.id)
            .context("找不到待编辑条目")?
            .clone();
        self.fields.apply(&mut row)?;
        import.table.replace_record(self.id, row)?;
        save(import, &self.output, &[])
    }
}

impl Fields {
    fn apply(&self, entry: &mut TableEntry) -> Result<()> {
        if let Some(name) = &self.name {
            entry.description.clone_from(name);
        }
        if let Some(address) = &self.address {
            entry.address = Some(address.clone());
        }
        if self.kind.is_some() || self.len.is_some() || self.bit_start.is_some() {
            let old = entry.value_type;
            let kind = self
                .kind
                .or_else(|| old.map(ValueType::kind))
                .unwrap_or(Kind::Group);
            let len = self
                .len
                .or_else(|| {
                    old.filter(|ty| ty.kind() == kind || entry.metadata.unresolved_code_page)
                        .map(ValueType::len)
                })
                .unwrap_or(0);
            if self.kind.is_some() {
                entry.metadata.unresolved_code_page = false;
                if !matches!(kind, Kind::Custom(_)) {
                    entry.metadata.custom_name = None;
                }
            }
            ensure!(
                kind == Kind::Bits || self.bit_start.is_none(),
                "--bit-start 仅用于 bits"
            );
            entry.value_type = match kind {
                Kind::Group => {
                    ensure!(self.len.is_none(), "分组没有宽度");
                    None
                }
                Kind::Bits => Some(ValueType::bits(
                    self.bit_start
                        .or_else(|| old.map(ValueType::bit_start))
                        .unwrap_or(0),
                    len,
                )?),
                kind => Some(ValueType::new(kind, len)?),
            };
        }
        ensure!(
            entry.value_type.is_none() || entry.address.is_some(),
            "数值条目需要 --address 表达式"
        );
        let kind = entry.value_type.map(ValueType::kind);
        if let Some(name) = &self.custom_name {
            ensure!(
                matches!(kind, Some(Kind::Custom(_) | Kind::UnboundCustom)),
                "--custom-name 只用于自定义数值类型"
            );
            ensure!(name.len() <= 4096, "自定义类型名称超过 4096 字节");
            entry.metadata.custom_name = (!name.is_empty()).then(|| name.clone());
        }
        if self.hex || self.binary || self.decimal {
            ensure!(
                kind.is_some_and(|k| k.is_numeric() || k == Kind::Bits),
                "进制选项只能用于数值或位字段"
            );
            ensure!(
                !self.binary || kind == Some(Kind::Bits),
                "--binary 只能用于位字段"
            );
            entry.show_hex = self.hex;
            entry.show_binary = self.binary;
        }
        if !kind.is_some_and(|k| k.is_numeric() || matches!(k, Kind::Bits | Kind::UnboundCustom)) {
            entry.show_hex = false;
        }
        if !matches!(kind, Some(Kind::Bits | Kind::UnboundCustom)) {
            entry.show_binary = false;
        }
        let meta = &mut entry.metadata;
        if let Some(text) = &self.color {
            meta.color = if text.eq_ignore_ascii_case("default") {
                None
            } else {
                ensure!(
                    text.len() == 6 && text.bytes().all(|b| b.is_ascii_hexdigit()),
                    "颜色格式必须为 BBGGRR 或 default"
                );
                Some(u32::from_str_radix(text, 16)?)
            };
        }
        if let Some(on) = self.zero_terminate {
            ensure!(
                kind.is_some_and(Kind::is_text) || meta.unresolved_code_page,
                "--zero-terminate 仅用于字符串"
            );
            meta.zero_terminate = on;
        }
        if let Some(collapsed) = self.collapsed {
            meta.options.hide_children = collapsed;
        }
        if self.clear_list || self.link.is_some() || !self.item.is_empty() {
            meta.dropdown = None;
            meta.dropdown_link = self.link.clone();
        }
        if !self.item.is_empty() {
            let mut list = DropDown::parse(&self.item.join("\n"))?;
            list.read_only = self.read_only;
            list.description_only = self.description_only;
            list.display_as_item = true;
            meta.dropdown = Some(list);
        }
        if self.clear_hotkeys {
            meta.hotkeys.clear();
        }
        for spec in &self.hotkey {
            meta.hotkeys.push(parse_hotkey(spec)?);
        }
        Ok(())
    }
}

fn parse_hotkey(spec: &str) -> Result<RecordHotkey> {
    let (key, action) = spec
        .split_once('=')
        .context("热键应使用 H=toggle 或 A=add:5")?;
    let key = key.to_ascii_uppercase();
    ensure!(
        key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric(),
        "热键需要一个字母或数字"
    );
    let (action, value) = action.split_once(':').unwrap_or((action, ""));
    let op = match action {
        "toggle" => RecordAction::Toggle,
        "increase" => RecordAction::AllowIncrease,
        "decrease" => RecordAction::AllowDecrease,
        "freeze" => RecordAction::Activate,
        "thaw" => RecordAction::Deactivate,
        "set" => RecordAction::Set,
        "add" => RecordAction::Increase,
        "sub" => RecordAction::Decrease,
        _ => bail!("热键动作应为 toggle、increase、decrease、freeze、thaw、set、add 或 sub"),
    };
    ensure!(
        op.needs_value() == !value.is_empty(),
        "仅 set、add、sub 动作需要在冒号后提供数值"
    );
    Ok(RecordHotkey {
        id: None,
        action: op,
        keys: vec![17, 18, u16::from(key.as_bytes()[0])],
        value: value.into(),
        description: String::new(),
        enabled_in_file: true,
        only_while_down: false,
    })
}
