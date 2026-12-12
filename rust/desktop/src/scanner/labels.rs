use super::*;

pub(crate) const fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::U8 => "无符号 8 位（u8）",
        Kind::U16 => "无符号 16 位（u16）",
        Kind::U32 => "无符号 32 位（u32）",
        Kind::U64 => "无符号 64 位（u64）",
        Kind::I8 => "有符号 8 位（i8）",
        Kind::I16 => "有符号 16 位（i16）",
        Kind::I32 => "有符号 32 位（i32）",
        Kind::I64 => "有符号 64 位（i64）",
        Kind::F32 => "单精度浮点（f32）",
        Kind::F64 => "双精度浮点（f64）",
        Kind::Utf8 => "UTF-8 字符串",
        Kind::CodePage(encoding) => encoding.label(),
        Kind::Custom(_) => "自定义数值",
        Kind::UnboundCustom => "自定义 · 待绑定",
        Kind::Utf16 => "UTF-16 LE 字符串",
        Kind::Bytes => "字节序列（AOB）",
        Kind::Bits => "位序列",
        Kind::Group => "组合模式",
    }
}

pub(super) const fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Exact => "精确值",
        Mode::Between => "介于两值之间",
        Mode::Greater => "大于",
        Mode::Less => "小于",
        Mode::Unknown => "未知初始值",
        Mode::Changed => "已改变",
        Mode::Unchanged => "未改变",
        Mode::Increased => "已增加",
        Mode::Decreased => "已减少",
        Mode::IncreasedBy => "增加指定幅度",
        Mode::DecreasedBy => "减少指定幅度",
        Mode::Refresh => "刷新当前候选地址",
    }
}

pub(super) const fn float_label(mode: FloatMode) -> &'static str {
    match mode {
        FloatMode::Exact => "二进制精确",
        FloatMode::Rounded => "四舍五入",
        FloatMode::Extreme => "扩展容差",
        FloatMode::Truncated => "截断",
    }
}

pub(super) fn valid_mode(kind: Kind, mode: Mode, next: bool) -> bool {
    match mode {
        Mode::Exact => true,
        Mode::Between | Mode::Greater | Mode::Less => kind.is_numeric(),
        Mode::Unknown => !next && kind != Kind::Group,
        Mode::Changed | Mode::Unchanged | Mode::Refresh => next,
        Mode::Increased | Mode::Decreased | Mode::IncreasedBy | Mode::DecreasedBy => {
            next && kind.is_numeric()
        }
    }
}

pub(super) const fn takes_value(mode: Mode) -> bool {
    matches!(
        mode,
        Mode::Exact
            | Mode::Between
            | Mode::Greater
            | Mode::Less
            | Mode::IncreasedBy
            | Mode::DecreasedBy
    )
}

pub(super) const fn value_hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Bytes => "48 8B ?? ?F",
        Kind::Bits => "101?01",
        Kind::Group => "4:100 2:* f:1.25",
        Kind::Utf8 | Kind::Utf16 | Kind::CodePage(_) => "输入要搜索的文本",
        _ => "输入数值",
    }
}

pub(super) const fn length_unit(kind: Kind) -> &'static str {
    match kind {
        Kind::Bits => "位",
        Kind::Utf16 => "个 UTF-16 码元",
        _ => "字节",
    }
}
