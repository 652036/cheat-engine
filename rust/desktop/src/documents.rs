//! Document jobs yield typed results. Only the UI thread may attach them to
//! the workspace, after validating the current target and any unsaved state.
mod destination;
mod launch;
mod live;
pub(crate) use launch::Launch;
mod picker;
mod transitions;
pub(super) use transitions::Confirmation;
mod tasks;
pub(crate) use live::LiveSession;
pub(crate) use picker::{FileDialog, NativeDialog};
pub(crate) use tasks::FileTask;

use crate::{Studio, Tab, invalid, scanner::ScanWorkspace};
use ce_core::{Error, Result, Search, Snapshot, Table, TableImport};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
};

enum FileEvent {
    Snapshot(Snapshot, PathBuf, bool),
    Created(Snapshot),
    Saved(FileTask, PathBuf),
    ScanSession(Search, PathBuf),
    Workspace(Box<ScanWorkspace>, PathBuf),
    Table(TableImport, PathBuf),
    Live(Box<LiveSession>),
    Overwrite(FileTask, PathBuf),
}

pub(super) struct FileJob {
    receiver: Receiver<Result<FileEvent>>,
    description: &'static str,
}

impl Studio {
    pub(crate) fn execute_file_task(&mut self, task: FileTask, path: PathBuf, base: u64) {
        if self.file_job.is_some() || self.structure_job_running() {
            self.error("请等当前文件任务完成。");
            return;
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.file_directory = parent.to_path_buf();
        }
        match task {
            FileTask::OpenSnapshot => self.load_snapshot(path, base, false),
            FileTask::OpenNext => self.load_snapshot(path, base, true),
            FileTask::ImportTable => self.file_worker("正在读取地址表", move || {
                Ok(FileEvent::Table(Table::load(&path)?, path))
            }),
            FileTask::OpenScanWorkspace => {
                self.file_worker("正在读取扫描工作区", move || {
                    Ok(FileEvent::Workspace(
                        Box::new(ScanWorkspace::load(&path)?),
                        path,
                    ))
                })
            }
            FileTask::OpenScanSession => self.file_worker("正在读取扫描会话", move || {
                Ok(FileEvent::ScanSession(Search::load(&path)?, path))
            }),
            FileTask::ConnectLive => self.connect_live(path),
            FileTask::OpenAnalysis => {
                self.tab = Tab::Analysis;
                self.load_analysis_file(path);
            }
            FileTask::OpenManaged => self.load_managed_file(path),
            FileTask::ImportStructure => self.load_structure_file(path),
            FileTask::OpenPointerComparison => self.load_pointer_comparison_file(path),
            FileTask::OpenDump => self.open_dump_file(path),
            FileTask::CompareSnapshot => self.compare_snapshot_file(path),
            FileTask::OpenDebug => self.open_debugger(path),
            FileTask::OpenScript | FileTask::ImportPlugin => {
                self.tab = Tab::Extensions;
                self.extension_file(task, path, false);
            }
            FileTask::OpenPointers => self.open_pointer_results(path),
            FileTask::ImportLegacyPointers
            | FileTask::ImportLegacyScan
            | FileTask::ImportLegacyValues => {
                self.import_legacy_file(task, path);
            }
            FileTask::OpenScanReference => self.open_scan_reference(path),
            FileTask::SaveSnapshot
            | FileTask::SaveScanWorkspace
            | FileTask::SaveScanReference
            | FileTask::SaveScanSession
            | FileTask::ExportTable
            | FileTask::ExportStructure
            | FileTask::SaveScript
            | FileTask::SaveTrace
            | FileTask::SaveSelection
            | FileTask::SavePointers
            | FileTask::ExportScanResults => self.save_document(task, path, false),
        }
    }

    pub(crate) fn create_snapshot(&mut self, base: u64, len: usize, fill: u8) {
        self.file_worker("正在创建快照", move || {
            if !(1..=ce_core::MAX_SNAPSHOT_LEN).contains(&len) {
                return Err(invalid("快照长度不在允许范围内。"));
            }
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len)
                .map_err(|_| invalid("可用内存不足。"))?;
            bytes.resize(len, fill);
            Ok(FileEvent::Created(Snapshot::new(base, bytes)?))
        });
    }

    pub(super) fn load_snapshot(&mut self, path: PathBuf, base: u64, preserve_scan: bool) {
        self.file_worker("正在读取快照", move || {
            let image = Snapshot::load(&path, base)?;
            Ok(FileEvent::Snapshot(image, path, preserve_scan))
        });
    }

    pub(super) fn open_loaded_snapshot(
        &mut self,
        image: Snapshot,
        path: PathBuf,
        preserve_scan: bool,
    ) {
        let label = file_label(&path);
        self.remember_file(FileTask::OpenSnapshot, &path, image.base());
        self.replace_target(image, Some(path), preserve_scan);
        self.tab = Tab::Scan;
        if preserve_scan {
            self.notice(format!("已载入对比快照 {label} · 可以继续扫描"));
        } else {
            self.notice(format!("已载入快照 {label}"));
        }
    }

    pub(super) fn open_scan_session(&mut self, scan: Search, path: PathBuf) {
        self.remember_file(FileTask::OpenScanSession, &path, 0);
        self.replace_target(scan.image().clone(), Some(path.clone()), false);
        self.active_path = None;
        self.origin_label = Some(format!("会话 · {}", file_label(&path)));
        self.scanner.resume(scan);
        self.mark_scan_session_saved(path.clone());
        self.tab = Tab::Scan;
        self.notice(format!("已打开离线扫描会话 {}", file_label(&path)));
    }

    pub(super) fn open_loaded_table(&mut self, imported: TableImport, path: PathBuf) {
        let label = file_label(&path);
        self.remember_file(FileTask::ImportTable, &path, 0);
        self.use_table(imported, Some(path));
        if self.warnings.is_empty() {
            self.notice(format!("已导入 {label}"));
        } else {
            self.notice(format!(
                "已导入 {label} · {} 项导入提示",
                self.warnings.len()
            ));
        }
    }

    pub(super) fn use_table(&mut self, imported: TableImport, path: Option<PathBuf>) {
        self.table = imported.table;
        self.table_path = path;
        self.table_dirty = false;
        self.table_changed();
        self.warnings = imported.warnings;
        self.show_warnings = !self.warnings.is_empty();
        if self.tab == Tab::Scan {
            self.settings.show_dock = true;
        } else {
            self.tab = Tab::Table;
        }
    }

    pub(crate) fn confirm_overwrite(&mut self, task: FileTask, path: PathBuf) {
        if let Err(error) = self.check_save_destination(task, &path, false) {
            self.error(error);
            return;
        }
        self.request_change(Confirmation::Overwrite(task, path));
    }

    pub(super) fn save_document(&mut self, task: FileTask, path: PathBuf, overwrite: bool) {
        if let Err(error) = self.check_save_destination(task, &path, overwrite) {
            self.error(error);
            return;
        }
        match task {
            FileTask::SaveSnapshot => {
                let Some(image) = self.snapshot().cloned() else {
                    self.error("请先打开快照。");
                    return;
                };
                self.save_worker(task, path, overwrite, move |path| {
                    image.save(path, overwrite)
                });
            }
            FileTask::SaveScanWorkspace => self.save_scan_workspace(path, overwrite),
            FileTask::SaveScanReference => self.save_scan_reference(path, overwrite),
            FileTask::SaveScanSession => {
                let Some(scan) = self.scanner.result().cloned() else {
                    self.error("请先完成一次扫描。");
                    return;
                };
                self.save_worker(task, path, overwrite, move |path| {
                    scan.save(path, overwrite)
                });
            }
            FileTask::ExportTable => {
                let table = self.table.clone();
                self.save_worker(task, path, overwrite, move |path| {
                    table.save(path, overwrite)
                });
            }
            FileTask::ExportStructure => self.save_structure_file(path, overwrite),
            FileTask::SaveScript => self.extension_file(task, path, overwrite),
            FileTask::SaveTrace => self.save_debug_trace(path, overwrite),
            FileTask::SaveSelection => self.save_selected_bytes(path, overwrite),
            FileTask::SavePointers => self.save_pointer_results(path, overwrite),
            FileTask::ExportScanResults => self.export_scan_results(path, overwrite),
            _ => self.error("未知保存任务。"),
        }
    }

    pub(crate) fn save_worker(
        &mut self,
        task: FileTask,
        path: PathBuf,
        overwrite: bool,
        write: impl FnOnce(&Path) -> Result<()> + Send + 'static,
    ) {
        self.file_worker(task.title(), move || match write(&path) {
            Ok(()) => Ok(FileEvent::Saved(task, path)),
            Err(error) if !overwrite && already_exists(&error) => {
                Ok(FileEvent::Overwrite(task, path))
            }
            Err(error) => Err(error),
        });
    }

    fn saved_file(&mut self, task: FileTask, path: PathBuf) {
        let base = self.snapshot().map_or(0, Snapshot::base);
        self.remember_file(task, &path, base);
        let label = file_label(&path);
        match task {
            FileTask::SaveSnapshot => {
                if self.live.is_none() {
                    self.active_path = Some(path);
                    self.origin_label = None;
                    if let Some(editor) = self.editor.as_mut() {
                        editor.mark_clean();
                    }
                }
                self.notice(format!("已保存快照 {label}"));
            }
            FileTask::SaveScanWorkspace => {
                self.workspace_path = Some(path);
                self.mark_workspace_saved();
                if self.live.is_none()
                    && let Some(editor) = self.editor.as_mut()
                {
                    editor.mark_clean();
                }
                self.notice(format!("已保存扫描工作区 {label}，下次可离线恢复。"));
            }
            FileTask::SaveScanReference => {
                self.mark_scan_reference_saved(path);
                self.notice(format!("已保存扫描参照 {label}"));
            }
            FileTask::SavePointers => {
                self.mark_pointer_file_saved(path);
                self.notice(format!("已保存指针结果 {label}"));
            }
            FileTask::SaveScanSession => {
                self.mark_scan_session_saved(path);
                self.notice(format!(
                    "已保存本轮扫描数据 {label}，另存快照可保留后续编辑。"
                ));
            }
            FileTask::ExportTable => {
                self.table_path = Some(path);
                self.table_dirty = false;
                self.notice(format!("已导出 {label}"));
            }
            _ => self.notice(format!("已保存 {label}")),
        }
    }

    fn file_worker(
        &mut self,
        description: &'static str,
        read: impl FnOnce() -> Result<FileEvent> + Send + 'static,
    ) {
        if self.file_job.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        match thread::Builder::new()
            .name("document-file".into())
            .spawn(move || {
                let _ = sender.send(read());
            }) {
            Ok(_) => {
                self.file_job = Some(FileJob {
                    receiver,
                    description,
                });
                self.notice(description);
            }
            Err(error) => self.error(format!("无法启动文件操作 · {error}")),
        }
    }

    pub(super) fn poll_file_job(&mut self) {
        let Some(job) = self.file_job.as_ref() else {
            return;
        };
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(invalid("文件操作被中断。")),
        };
        let description = job.description;
        self.file_job = None;
        match result {
            Ok(FileEvent::Snapshot(image, path, preserve_scan)) => {
                if preserve_scan && !self.scanner.matches_layout(&image) {
                    self.error("对比快照必须与扫描结果具有相同的基址和字节数。");
                } else {
                    self.request_change(Confirmation::ReplaceSnapshot {
                        image,
                        path,
                        preserve_scan,
                    });
                }
            }
            Ok(FileEvent::Created(image)) => {
                self.request_snapshot(image, None, "未命名快照".into())
            }
            Ok(FileEvent::Saved(task, path)) => self.saved_file(task, path),
            Ok(FileEvent::Workspace(workspace, path)) => {
                self.request_change(Confirmation::ReplaceWorkspace(workspace, path))
            }
            Ok(FileEvent::ScanSession(scan, path)) => {
                self.request_change(Confirmation::ReplaceScanSession(scan, path))
            }
            Ok(FileEvent::Table(imported, path)) => {
                self.request_change(Confirmation::ReplaceTable(imported, path))
            }
            Ok(FileEvent::Live(session)) => {
                self.request_change(Confirmation::ReplaceWithLive(session))
            }
            Ok(FileEvent::Overwrite(task, path)) => self.confirm_overwrite(task, path),
            Err(error) => self.error(format!("{description}失败 · {error}")),
        }
    }
}

fn already_exists(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.kind() == io::ErrorKind::AlreadyExists)
}

pub(super) fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::Editor;
    use std::{fs, time::Duration};

    #[test]
    fn document_save_confirms_existing_destination_before_overwrite() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let target = folder.path().join("already.bin");
        fs::write(&target, [7, 8, 9])?;
        let mut studio = Studio {
            editor: Some(Editor::new(Snapshot::new(0, vec![1, 2, 3])?)),
            ..Studio::default()
        };
        studio.save_document(FileTask::SaveSnapshot, target.clone(), false);
        while let Some(job) = studio.file_job.as_ref() {
            match job
                .receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("file worker returned")?
            {
                FileEvent::Overwrite(FileTask::SaveSnapshot, path) => {
                    assert_eq!(path, target);
                    studio.file_job = None;
                }
                _ => panic!("save must request explicit overwrite"),
            }
        }
        assert_eq!(fs::read(&target)?, [7, 8, 9]);
        Ok(())
    }
}

#[cfg(test)]
mod workspace_tests;
