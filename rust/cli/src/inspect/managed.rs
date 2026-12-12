use super::*;
use anyhow::ensure;
use ce_core::{MAX_MANAGED_MEMBERS, MAX_MANAGED_TYPES, inspect_managed};

#[derive(clap::Args)]
pub(crate) struct Managed {
    /// 本地 .NET 托管 PE 或单个 Java .class 文件
    input: PathBuf,
    /// 完整类型名称应包含的子串，区分大小写
    #[arg(long, default_value = "")]
    filter: String,
    /// 只显示名称含此子串的字段、方法及其所属类型
    #[arg(long, default_value = "")]
    member: String,
    /// 最多显示多少个类型，0 表示仅计数
    #[arg(long, default_value_t = 100)]
    limit: usize,
    /// 所显示类型合计最多列出多少个成员，0 表示仅列类型和计数
    #[arg(long, default_value_t = 500)]
    members: usize,
}

pub(super) fn managed(args: &Managed) -> Result<Output> {
    ensure!(
        args.limit <= MAX_MANAGED_TYPES && args.members <= MAX_MANAGED_MEMBERS,
        "最多列出 {MAX_MANAGED_TYPES} 个类型和 {MAX_MANAGED_MEMBERS} 个成员"
    );
    let source = Snapshot::load(&args.input, 0)?;
    let file = inspect_managed(source.bytes())?;
    let total_types = file.types.len();
    let total_members = file.member_count();
    let mut report = Vec::new();
    let mut matched = 0;
    let mut matched_members = 0;
    let mut displayed = 0;
    let mut rows = String::new();
    for mut ty in file.types {
        if !ty.name.contains(&args.filter) {
            continue;
        }
        ty.fields.retain(|f| f.name.contains(&args.member));
        ty.methods.retain(|m| m.name.contains(&args.member));
        if !args.member.is_empty() && ty.fields.is_empty() && ty.methods.is_empty() {
            continue;
        }
        matched += 1;
        let field_count = ty.fields.len();
        let method_count = ty.methods.len();
        matched_members += field_count + method_count;
        if report.len() >= args.limit {
            continue;
        }
        writeln!(rows, "{}\t字段 {field_count}\t方法 {method_count}", ty.name)?;
        for (kind, members) in [("字段", &mut ty.fields), ("方法", &mut ty.methods)] {
            members.truncate(args.members - displayed);
            displayed += members.len();
            for member in members {
                let scope = if member.is_static(file.format) {
                    "静态"
                } else {
                    "实例"
                };
                writeln!(
                    rows,
                    "  {kind}\t{scope}\t{}\t{}",
                    member.name, member.signature
                )?;
            }
        }
        report.push(json!({
            "name":ty.name, "flags":ty.flags, "field_count":field_count, "method_count":method_count,
            "fields":ty.fields, "methods":ty.methods
        }));
    }
    let plain = format!(
        "{} {} · 类型 {} / {matched}（共 {total_types}） · 成员 {displayed} / {matched_members}（共 {total_members}）\n{rows}",
        file.format.label(),
        file.version,
        report.len()
    );
    Ok(Output::new(
        plain,
        json!({
            "format":file.format, "version":file.version,
            "total_types":total_types, "total_members":total_members, "matched":matched,
            "matched_members":matched_members, "displayed_members":displayed,
            "limited": report.len() < matched || displayed < matched_members, "types":report
        }),
    ))
}
