//! A save is only eligible to replace an active document of the same type.
//! Use the owner of the open file, never the spelling of its extension. This
//! also covers an explicitly opened snapshot named like a different format.
use super::FileTask;
use crate::{Studio, invalid};
use ce_core::{Error, Result, same_destination};
use std::{io::ErrorKind, path::Path};

struct Output<'a> {
    task: FileTask,
    path: &'a Path,
}

impl Output<'_> {
    /// The matching save command, if any, may still require confirmation.
    fn protect(&self, source: Option<&Path>, owner: Option<FileTask>, label: &str) -> Result<()> {
        let Some(source) = source else { return Ok(()) };
        if owner == Some(self.task) {
            return Ok(());
        }
        match same_destination(self.path, source) {
            Ok(false) => Ok(()),
            Ok(true) => Err(invalid(format!(
                "不能用「{}」覆盖{label} {}。请另选输出路径。",
                self.task.title(),
                source.display()
            ))),
            // A source on detached media is no longer a candidate for an
            // existing destination elsewhere. Never suppress permission errors.
            Err(Error::Io(err))
                if err.kind() == ErrorKind::NotFound
                    && source
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                Ok(())
            }
            Err(err) => Err(invalid(format!(
                "无法核对{label} {} 与输出路径 {}，已停止保存。{err}",
                source.display(),
                self.path.display()
            ))),
        }
    }
}

impl Studio {
    /// Check on selection, before presenting an overwrite request, and once
    /// more when the user accepts it. Jobs only write new paths with atomic
    /// no-clobber semantics until approval. This is a preflight, not a lock.
    pub(crate) fn check_save_destination(
        &self,
        task: FileTask,
        path: &Path,
        overwrite: bool,
    ) -> Result<()> {
        use FileTask::*;
        let script_owner = self.saving_editor_script().then_some(SaveScript);
        // A library export must not take over the editor's file, even if it
        // was moved away while still open. Other fresh paths use no-clobber.
        let plugin_export = task == SaveScript && script_owner.is_none();
        if !overwrite && !plugin_export {
            match path.symlink_metadata() {
                Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
                Err(err) => {
                    return Err(invalid(format!(
                        "无法检查输出路径 {}，已停止保存。{err}",
                        path.display()
                    )));
                }
                Ok(_) => {}
            }
        }
        let out = Output { task, path };
        out.protect(self.active_path.as_deref(), Some(SaveSnapshot), "当前快照")?;
        out.protect(
            self.workspace_path.as_deref(),
            Some(SaveScanWorkspace),
            "当前扫描工作区",
        )?;
        for source in self.table.protected_sources() {
            out.protect(Some(source), None, "导入时跳过部分内容的 CT 原件")?;
        }
        out.protect(self.table_path.as_deref(), Some(ExportTable), "当前地址表")?;
        out.protect(self.script_source_path(), script_owner, "当前 Lua 脚本")?;
        let (structure, original) = self.structure_source_paths();
        out.protect(original, None, "导入时跳过部分内容的结构原件")?;
        out.protect(structure, Some(ExportStructure), "当前结构布局")?;
        out.protect(self.binary_source_path(), None, "分析中的二进制文件")?;
        out.protect(self.dump_source_path(), None, "当前转储原件")?;
        out.protect(self.managed_source_path(), None, "当前托管文件")?;
        out.protect(self.memory_reference_path(), None, "内存对比快照")?;
        if let Some(live) = &self.live {
            out.protect(Some(live.name()), None, "当前协作缓冲区")?;
        }
        if let Some((endpoint, linked)) = self.debug_endpoint_paths() {
            out.protect(Some(endpoint), None, "当前调试端点")?;
            out.protect(Some(&linked), None, "调试端点配套的缓冲区")?;
        }
        out.protect(self.trace_source_path(), Some(SaveTrace), "当前调试轨迹")?;
        for (owner, source) in self.scan_protected_files() {
            let label = match owner {
                SaveSnapshot => "扫描历史或指针对比快照",
                SaveScanSession => "当前扫描会话",
                SaveScanReference | OpenScanReference => "扫描参照",
                SavePointers => "当前指针结果",
                ImportLegacyPointers | ImportLegacyScan => "原版 CE 数据文件",
                _ => "正在使用的扫描文件",
            };
            out.protect(Some(source), owner.save().then_some(owner), label)?;
        }
        Ok(())
    }
}
