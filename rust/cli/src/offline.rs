use crate::{FormatArgs, ImageArgs, Output, TypeArgs, hex_address, load, terminal_field};
use anyhow::{Context, Result, bail, ensure};
use ce_core::{
    Alignment, DumpFile, Editor, FloatMode, Kind, Mode, ModuleMap, Patch, PointerConstraints,
    PointerOptions, PointerSet, Progress, Query, RangeSpec, ResultRows, RowEdit, Search,
    SearchFamily, SearchOptions, Snapshot, StructureField, StructureLayout, Table, TableEntry,
    ValueType, disassemble, inspect_binary_file, parse_address, parse_address_offset,
    read_structure, scan_pointers_with,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

const VALUE_PREVIEW_BYTES: usize = 128;

mod analysis;
mod editor;
mod pointers;
mod scan;
mod table;

pub use analysis::{AnalyzeCommand, analyze};
pub use editor::{DumpArgs, EditArgs, dump, edit};
pub use pointers::{PointerArgs, pointers};
pub use scan::{ScanArgs, scan};
pub use table::{TableCommand, table};

fn value_preview(ty: ValueType, bytes: &[u8], hex: bool) -> (String, bool) {
    if bytes.len() > VALUE_PREVIEW_BYTES {
        return (
            format!("{} …", byte_text(&bytes[..VALUE_PREVIEW_BYTES])),
            true,
        );
    }
    (
        ty.format(bytes, hex).unwrap_or_else(|_| byte_text(bytes)),
        false,
    )
}

fn display_path(path: &Path) -> String {
    path.display().to_string()
}

fn byte_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(3));
    for (index, byte) in bytes.iter().enumerate() {
        if index != 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02X}");
    }
    out
}

fn value_row(address: u64, value: &str) -> Value {
    json!({"address": address, "address_hex": hex_address(address), "value": value})
}

#[derive(Args)]
pub(crate) struct SaveArgs {
    /// 写入指定输出文件
    #[arg(long)]
    out: PathBuf,
    /// 允许替换已有输出文件
    #[arg(long)]
    overwrite: bool,
}

impl SaveArgs {
    fn snapshot(&self, snapshot: &Snapshot) -> Result<()> {
        snapshot
            .save(&self.out, self.overwrite)
            .with_context(|| format!("保存快照 {}", self.out.display()))
    }
}

pub(crate) fn typed_patch(
    image: &Snapshot,
    address: u64,
    ty: ValueType,
    hex: bool,
    value: &str,
) -> Result<Patch> {
    let old = image.read(address, ty.width())?;
    Ok(Patch {
        address,
        bytes: ty.encode(value, old, hex)?,
    })
}

fn save_patch(image: Snapshot, patch: Option<Patch>, save: &SaveArgs) -> Result<bool> {
    let mut editor = Editor::new(image);
    let changed = patch
        .map(|patch| editor.apply(vec![patch]))
        .transpose()?
        .unwrap_or(false);
    save.snapshot(editor.image())?;
    Ok(changed)
}

fn saved_edit(path: &Path, changed: bool) -> Output {
    Output::new(
        format!("已保存快照 {}\n", terminal_field(&path.to_string_lossy())),
        json!({"path": display_path(path), "changed": changed}),
    )
}

fn append_warnings(plain: &mut String, warnings: &[String]) -> Result<()> {
    for warning in warnings {
        writeln!(plain, "警告：{}", terminal_field(warning))?;
    }
    Ok(())
}
