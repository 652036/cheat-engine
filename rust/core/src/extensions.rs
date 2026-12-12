//! Lua 5.4 over one immutable snapshot. No reader or writer for external targets
//! is in this module. Edits leave the VM as a reviewable, snapshot-bound batch.

mod api;
mod registry;
mod vm;

pub use registry::{InstallResult, InstalledPlugin, Manifest, Registry, default_registry_dir};

use crate::{Editor, Error, ModuleMap, Patch, Result, Snapshot, Table, memory::open_regular};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
pub const MAX_LUA_HEAP: usize = 8 * 1024 * 1024;
pub const MAX_INSTRUCTIONS: usize = 1_000_000;
pub const MAX_SCRIPT_SECONDS: u64 = 2;
pub const MAX_SCRIPT_EDITS: usize = 4096;
pub const MAX_OUTPUT_ROWS: usize = 1024;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub const MAX_EDIT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Inspect,
    Preview,
}

impl Access {
    pub fn label(self) -> &'static str {
        match self {
            Self::Inspect => "只读",
            Self::Preview => "可提出修改",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScriptContext {
    pub image: Snapshot,
    pub table: Arc<Table>,
    pub modules: ModuleMap,
    pub pointer_width: usize,
}

impl ScriptContext {
    pub fn new(image: Snapshot) -> Self {
        Self {
            image,
            table: Arc::default(),
            modules: ModuleMap::default(),
            pointer_width: 8,
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct ScriptControl(Arc<AtomicBool>);

impl ScriptControl {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct OutputRow {
    pub label: String,
    pub value: String,
    pub address: Option<u64>,
}

/// A preview cannot be constructed or modified outside this module. The original
/// allocation remains shared until application, so a stale result can never
/// silently apply to a different document with the same length and base.
#[derive(Debug)]
pub struct Preview {
    source: Snapshot,
    rows: Vec<OutputRow>,
    changes: Vec<Patch>,
}

impl Preview {
    pub fn rows(&self) -> &[OutputRow] {
        &self.rows
    }
    pub fn changes(&self) -> &[Patch] {
        &self.changes
    }
    pub fn original(&self) -> &Snapshot {
        &self.source
    }

    pub fn still_current(&self, image: &Snapshot) -> bool {
        self.source.same_layout(image) && std::ptr::eq(self.source.bytes(), image.bytes())
    }

    /// Apply through the ordinary offline undo history, with no external write route.
    pub fn apply(self, editor: &mut Editor) -> Result<bool> {
        editor.apply(self.into_changes(editor.image())?)
    }

    /// Recover the checked batch for a local editor with a shared transaction path.
    pub fn into_changes(self, image: &Snapshot) -> Result<Vec<Patch>> {
        if !self.still_current(image) {
            return Err(invalid("脚本运行后的数据源已变化，请重新预览"));
        }
        // No stale reference needs to survive this check. Releasing the VM's
        // last reference avoids a full clone when the editor is the only owner.
        drop(self.source);
        Ok(self.changes)
    }
}

pub fn run_script(
    context: ScriptContext,
    source: &str,
    access: Access,
    control: &ScriptControl,
) -> Result<Preview> {
    if !matches!(context.pointer_width, 4 | 8) {
        return Err(invalid("指针宽度须为 4 或 8 字节"));
    }
    check_source(source)?;
    if control.is_cancelled() {
        return Err(Error::Cancelled);
    }
    vm::run(context, source, access, control)
}

/// Validate Lua source without running it. Useful for plugins and editor diagnostics.
pub fn check_script(source: &str) -> Result<()> {
    check_source(source)?;
    vm::compile(source)
}

/// Read UTF-8 text for the editor. Syntax errors remain editable.
pub fn load_script(path: &Path) -> Result<String> {
    let source = read_text(path, MAX_SCRIPT_BYTES)?;
    check_source(&source)?;
    Ok(source)
}

pub fn save_script(path: &Path, source: &str, overwrite: bool) -> Result<()> {
    check_source(source)?;
    crate::save_bytes(path, source.as_bytes(), overwrite)
}

fn check_source(source: &str) -> Result<()> {
    if source.len() > MAX_SCRIPT_BYTES {
        return Err(invalid("脚本不能超过 64 KiB"));
    }
    if source.as_bytes().contains(&0) || source.starts_with('\x1b') {
        return Err(invalid("只接受 UTF-8 Lua 文本，不允许字节码或空字节"));
    }
    if source
        .chars()
        .any(|c| (c.is_control() && !matches!(c, '\t' | '\r' | '\n')) || directional_control(c))
    {
        return Err(invalid("请用显式 Lua 转义序列表示控制字符，避免误读源码"));
    }
    Ok(())
}

fn directional_control(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn read_text(path: &Path, max: usize) -> Result<String> {
    let file = open_regular(path)?;
    if file.metadata()?.len() > max as u64 {
        return Err(invalid(format!("文件超过 {max} 字节上限")));
    }
    let mut data = vec![];
    file.take(max as u64 + 1).read_to_end(&mut data)?;
    if data.len() > max {
        return Err(invalid("文件读取时超过大小限制"));
    }
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&data);
    String::from_utf8(data.to_vec()).map_err(|_| invalid("文件内容必须为 UTF-8 文本"))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}
