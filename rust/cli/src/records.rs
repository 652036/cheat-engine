//! Address-table operations use the same checked core as the desktop.
//! CLI record actions always require a destination and never run a CT hotkey.
mod data;
mod describe;
mod edit;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::PathBuf,
};

use crate::{ImageArgs, Output, hex_address, terminal_field};
use anyhow::{Context, Result, bail, ensure};
use ce_core::{
    Address, DropDown, Editor, FreezeBook, FreezeMode, Kind, ModuleMap, RecordAction, RecordHotkey,
    RecordMove, RecordOffset, Table, TableEntry, TableImport, ValueType, parse_address,
    parse_address_offset,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;

#[derive(Subcommand)]
pub(crate) enum RecordCommand {
    /// 检查 CT 结构、符号、分组与元数据，不需要快照
    List {
        table: PathBuf,
        /// 按描述或地址表达式筛选
        #[arg(long)]
        find: Option<String>,
        #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u32).range(1..=20_000))]
        limit: u32,
    },
    /// 新建地址表，或向已有表添加条目和分组
    Add(Box<edit::Add>),
    /// 编辑条目定义、类型、颜色、下拉列表及热键
    Edit(Box<edit::Edit>),
    /// 复制选定子树到新 CT，或者合并到 --into 指定的 CT
    Copy {
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        into: Option<PathBuf>,
        #[arg(long, requires = "into")]
        parent: Option<u64>,
    },
    /// 删除选定条目及子项
    Remove(Selection),
    /// 移动条目及其子项，省略 --parent 表示移到根
    Move {
        #[command(flatten)]
        selection: Selection,
        #[arg(long)]
        parent: Option<u64>,
    },
    /// 同级选中块整体上移或下移
    Reorder {
        #[command(flatten)]
        selection: Selection,
        #[arg(long, value_enum)]
        direction: Direction,
    },
    /// 批量调整基址，或使用 --last-pointer 调整最后一级指针偏移
    Relocate {
        #[command(flatten)]
        selection: Selection,
        /// 默认十六进制，# 开头为十进制
        #[arg(long,allow_hyphen_values=true,value_parser=parse_address_offset)]
        delta: i64,
        #[arg(long)]
        last_pointer: bool,
    },
    /// 设置或移除自定义符号，通过 --address 指定表达式
    Symbol {
        table: PathBuf,
        name: String,
        #[arg(long, required_unless_present = "remove", conflicts_with = "remove")]
        address: Option<Address>,
        #[arg(long)]
        remove: bool,
        #[command(flatten)]
        output: Destination,
    },
    /// 在快照中解析一个或多个含符号的地址表达式
    Resolve {
        #[command(flatten)]
        source: data::Source,
        #[arg(required = true)]
        expression: Vec<String>,
    },
    /// 按 ID 批量写入快照副本，全部校验后一次提交
    Write {
        #[command(flatten)]
        source: data::Source,
        /// 条目编号=数值，可重复
        #[arg(long, required = true, value_name = "ID=VALUE")]
        set: Vec<String>,
        #[command(flatten)]
        output: Destination,
    },
    /// 从旧快照恢复选中值，在目标快照重新解析指针
    Restore(data::Frames),
    /// 按基准快照为后一帧执行一次冻结、只增或只减检查
    Freeze {
        #[command(flatten)]
        frames: data::Frames,
        #[arg(long, value_enum, default_value = "exact")]
        mode: data::Mode,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Direction {
    Up,
    Down,
}

#[derive(Args)]
pub(crate) struct Destination {
    /// 输出文件，默认拒绝覆盖
    #[arg(long, alias = "output")]
    out: PathBuf,
    /// 允许替换输出文件，不适用于有损导入自身来源
    #[arg(long)]
    overwrite: bool,
}

#[derive(Args)]
pub(crate) struct Selection {
    table: PathBuf,
    /// 条目编号，可重复，或用逗号分隔
    #[arg(long, required = true, value_delimiter = ',')]
    id: Vec<u64>,
    #[command(flatten)]
    output: Destination,
}

impl Selection {
    fn modify(
        &self,
        operation: impl FnOnce(&mut Table, &BTreeSet<u64>) -> ce_core::Result<()>,
    ) -> Result<Output> {
        let mut import = Table::load(&self.table)?;
        let ids = self.id.iter().copied().collect();
        operation(&mut import.table, &ids)?;
        save(import, &self.output, &[])
    }
}

fn append_warnings(plain: &mut String, warnings: &[String]) -> Result<()> {
    for warning in warnings {
        writeln!(plain, "警告　{}", terminal_field(warning))?;
    }
    Ok(())
}

fn save(import: TableImport, target: &Destination, added: &[u64]) -> Result<Output> {
    import.table.save(&target.out, target.overwrite)?;
    let count = import.table.iter().count();
    let mut plain = format!(
        "已保存 {} 个条目至 {}\n",
        count,
        terminal_field(&target.out.to_string_lossy())
    );
    if !added.is_empty() {
        writeln!(plain, "新条目编号　{added:?}")?;
    }
    append_warnings(&mut plain, &import.warnings)?;
    Ok(Output::new(
        plain,
        json!({"path":target.out.to_string_lossy(),"count":count,"added":added,"warnings":import.warnings}),
    ))
}

pub(crate) fn run(command: &RecordCommand) -> Result<Output> {
    use RecordCommand::*;
    match command {
        List { table, find, limit } => {
            describe::list(Table::load(table)?, find.as_deref(), *limit as usize)
        }
        Add(args) => args.run(),
        Edit(args) => args.run(),
        Copy {
            selection,
            into,
            parent,
        } => {
            let mut from = Table::load(&selection.table)?;
            let copy = from
                .table
                .copy_records(&selection.id.iter().copied().collect())?;
            if let Some(into) = into {
                let mut import = Table::load(into)?;
                let added = import.table.insert_records(*parent, copy)?;
                import.warnings.append(&mut from.warnings);
                save(import, &selection.output, &added)
            } else {
                save(
                    TableImport {
                        table: copy,
                        warnings: from.warnings,
                    },
                    &selection.output,
                    &[],
                )
            }
        }
        Remove(selection) => selection.modify(Table::remove_records),
        Move { selection, parent } => {
            selection.modify(|table, ids| table.reparent_records(ids, *parent))
        }
        Reorder {
            selection,
            direction,
        } => selection.modify(|table, ids| {
            table.reorder_records(
                ids,
                match direction {
                    Direction::Up => RecordMove::Up,
                    Direction::Down => RecordMove::Down,
                },
            )
        }),
        Relocate {
            selection,
            delta,
            last_pointer,
        } => selection.modify(|table, ids| {
            table.relocate_records(
                ids,
                *delta,
                if *last_pointer {
                    RecordOffset::LastPointer
                } else {
                    RecordOffset::Base
                },
            )
        }),
        Symbol {
            table,
            name,
            address,
            remove,
            output,
        } => {
            let mut import = Table::load(table)?;
            let existing = import
                .table
                .symbols
                .keys()
                .find(|k| k.eq_ignore_ascii_case(name))
                .cloned();
            if *remove {
                let original = existing.context("待移除的符号不存在")?;
                import.table.symbols.remove(&original);
            } else {
                let address = address.clone().context("需要 --address 表达式")?;
                import
                    .table
                    .symbols
                    .insert(existing.unwrap_or_else(|| name.to_owned()), address);
            }
            save(import, output, &[])
        }
        Resolve { source, expression } => source.resolve(expression),
        Write {
            source,
            set,
            output,
        } => source.write(set, output),
        Restore(frames) => frames.run(None),
        Freeze { frames, mode } => frames.run(Some(*mode)),
    }
}
