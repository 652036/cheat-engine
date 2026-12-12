//! File-only inspection commands. No input is executed or used to locate external files.

mod binary;
mod dump;
mod find;
mod managed;
mod structure;

use super::{ImageArgs, Output, hex_address};
use anyhow::Result;
use ce_core::{Snapshot, differences};
use clap::Subcommand;
use serde_json::json;
use std::{fmt::Write as _, path::PathBuf};

#[derive(Subcommand)]
pub(super) enum InspectCommand {
    /// 从光标位置单次查找字节模式或文本
    Find(find::Find),
    /// 列出文件内部定义的符号与文件偏移
    Symbols(binary::Symbols),
    /// 浏览 .NET 或 Java 的类型、字段及方法声明
    Managed(managed::Managed),
    /// 在有实际文件字节的节区内换算虚拟地址与文件偏移
    Map(binary::Map),
    /// 提取二进制文件的节区数据
    Section(binary::Section),
    /// 比较多个结构样本，支持手动布局或启发式识别
    Compare(structure::Compare),
    /// 在用户指定的转储段内统一查找，逐段返回真实虚拟地址
    Scan(dump::Scan),
    /// 只读列出本地 Minidump 或 ELF Core 包含的实际内存段
    Regions { input: PathBuf },
    /// 提取单个转储内存段或段内子范围，保留真实基址信息
    Extract(dump::Extract),
    /// 逐字节比较长度相同的原始快照，列出连续差异区间
    Diff {
        #[command(flatten)]
        image: ImageArgs,
        /// 要比较的第二份原始快照
        other: PathBuf,
        /// 最多显示的区间数，0 表示仅显示总计
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
}

pub(super) fn run(command: &InspectCommand) -> Result<Output> {
    match command {
        InspectCommand::Find(args) => find::find(args),
        InspectCommand::Symbols(args) => binary::symbols(args),
        InspectCommand::Managed(args) => managed::managed(args),
        InspectCommand::Map(args) => binary::map(args),
        InspectCommand::Section(args) => binary::section(args),
        InspectCommand::Compare(args) => structure::compare(args),
        InspectCommand::Scan(args) => dump::scan(args),
        InspectCommand::Regions { input } => dump::regions(input),
        InspectCommand::Extract(args) => dump::extract(args),
        InspectCommand::Diff {
            image,
            other,
            limit,
        } => {
            let source = image.load()?;
            let second = Snapshot::load(other, image.base)?;
            let diff = differences(&source, &second, *limit)?;
            let mut plain = format!(
                "{} 个字节不同，共 {} 个区间，显示 {} 个\n",
                diff.bytes_changed,
                diff.total_runs,
                diff.runs.len()
            );
            for run in &diff.runs {
                writeln!(plain, "{}\t{} 字节", hex_address(run.address), run.length)?;
            }
            Ok(Output::new(plain, json!(diff)))
        }
    }
}

pub(crate) fn reference_schema(field: &ce_core::StructureField) -> serde_json::Value {
    let Some(reference) = &field.reference else {
        return serde_json::Value::Null;
    };
    json!({
        "target":reference.name(),
        "local":reference.local().is_some(),
        "nested":reference.nested,
        "child_start":reference.child_start,
        "expand_changes_address":reference.expand_changes_address,
    })
}
