//! Source changes, cancellation, and loss-of-work prompts share the same path
//! whether requested by a dialog, the command line, a tool, or drag and drop.
use super::{FileTask, LiveSession, file_label};
use crate::{Studio, Tab, TargetChange, egui};
use ce_core::{Search, Snapshot, Table, TableImport};
use std::path::PathBuf;

pub(crate) enum Confirmation {
    StartTutorial,
    ResetTutorial,
    ReplaceSnapshot {
        image: Snapshot,
        path: PathBuf,
        preserve_scan: bool,
    },
    ReplaceDerived {
        image: Snapshot,
        path: Option<PathBuf>,
        label: String,
        jump: Option<u64>,
    },
    ReplaceWithLive(Box<LiveSession>),
    ReplaceScanSession(Search, PathBuf),
    ReplaceWorkspace(Box<crate::scanner::ScanWorkspace>, PathBuf),
    ReplaceTable(TableImport, PathBuf),
    ExampleTable(Table),
    NewTable,
    CloseTarget,
    Overwrite(FileTask, PathBuf),
    Close,
    DisconnectLive,
}

impl Confirmation {
    pub(crate) fn prompt(&self, app: &Studio) -> (&'static str, String, &'static str) {
        let (title, message, approve) = match self {
            Self::StartTutorial => ("进入练习？", "即将打开内置练习快照。".into(), "打开教程"),
            Self::ResetTutorial => (
                "重置教程？",
                "即将恢复练习快照初始状态。".into(),
                "重置教程",
            ),
            Self::ReplaceSnapshot { path, .. } => (
                "切换快照？",
                format!("即将载入 {}。", file_label(path)),
                "载入快照",
            ),
            Self::ReplaceDerived { label, .. } => {
                ("切换数据源？", format!("即将载入 {label}。"), "载入快照")
            }
            Self::ReplaceWithLive(_) => (
                "连接协作缓冲区？",
                "即将切换到指定程序发布的缓冲区。".into(),
                "继续连接",
            ),
            Self::ReplaceWorkspace(_, path) => (
                "打开扫描工作区？",
                format!("将从 {} 恢复离线快照、扫描页和参照。", file_label(path)),
                "打开工作区",
            ),
            Self::ReplaceScanSession(_, path) => (
                "恢复扫描会话？",
                format!("即将从 {} 恢复离线快照和扫描结果。", file_label(path)),
                "打开会话",
            ),
            Self::ReplaceTable(_, path) => (
                "替换地址表？",
                format!("即将导入 {}。", file_label(path)),
                "导入并替换",
            ),
            Self::ExampleTable(_) => (
                "载入示例地址表？",
                "当前地址表将被练习用的六个示例条目替换。".into(),
                "载入示例",
            ),
            Self::NewTable => (
                "新建空白地址表？",
                "当前地址表将被替换。".into(),
                "继续新建",
            ),
            Self::CloseTarget => (
                "关闭数据源？",
                "当前扫描会结束，地址表条目会保留。".into(),
                "关闭数据源",
            ),
            Self::Overwrite(_, path) => (
                "覆盖文件？",
                format!("文件已经存在，继续会替换其中的内容。\n{}", path.display()),
                "覆盖文件",
            ),
            Self::DisconnectLive => (
                "断开连接？",
                "将保留最近收到的离线快照。".into(),
                "断开连接",
            ),
            Self::Close => ("退出工作台？", "".into(), "退出"),
        };
        let losses = app.losses(self);
        let message = if losses.is_empty() {
            message
        } else if message.is_empty() {
            losses
        } else {
            format!("{losses}\n{message}")
        };
        (title, message, approve)
    }
}

impl Studio {
    pub(crate) fn request_snapshot(
        &mut self,
        image: Snapshot,
        path: Option<PathBuf>,
        label: String,
    ) {
        self.request_change(Confirmation::ReplaceDerived {
            image,
            path,
            label,
            jump: None,
        });
    }

    /// Commit the target and navigation as one transaction. A cancelled source
    /// change must never jump the cursor of the previous source.
    pub(crate) fn request_snapshot_at(&mut self, image: Snapshot, label: String, address: u64) {
        if image.offset(address).is_err() {
            self.error("选中的地址不在该转储段内。");
            return;
        }
        self.request_change(Confirmation::ReplaceDerived {
            image,
            path: None,
            label,
            jump: Some(address),
        });
    }

    /// Data that persists independently, such as a CT loaded while working on
    /// a snapshot, is not considered lost when the scanner changes targets.
    fn losses(&self, request: &Confirmation) -> String {
        use Confirmation::*;
        let exiting = matches!(request, Close);
        let table = exiting || matches!(request, ReplaceTable(..) | ExampleTable(_) | NewTable);
        let source = exiting
            || !matches!(
                request,
                ReplaceTable(..) | ExampleTable(_) | NewTable | Overwrite(..)
            );
        let reset_scan = source
            && !matches!(
                request,
                DisconnectLive
                    | ReplaceSnapshot {
                        preserve_scan: true,
                        ..
                    }
            );
        let mut dirty = Vec::new();
        if source && !matches!(request, DisconnectLive) && self.snapshot_dirty() {
            dirty.push("快照");
        }
        if table && self.table_dirty {
            dirty.push("地址表");
        }
        if (table || source) && self.has_record_draft() {
            dirty.push("地址条目草稿");
        }
        let attaches_first_source = self.snapshot().is_none()
            && matches!(
                request,
                ReplaceSnapshot { .. } | ReplaceDerived { .. } | ReplaceWithLive(_)
            );
        if reset_scan && !attaches_first_source && self.has_unsaved_scans() {
            dirty.push("扫描页或参照");
        }
        let reset_pointers = match request {
            ReplaceSnapshot {
                image,
                preserve_scan,
                ..
            } => self.classify_change(image, true, *preserve_scan) == TargetChange::Replace,
            ReplaceDerived { image, path, .. } => {
                self.classify_change(image, path.is_some(), false) == TargetChange::Replace
            }
            ReplaceWorkspace(workspace, _) => {
                self.classify_change(&workspace.image, true, false) == TargetChange::Replace
            }
            ReplaceScanSession(scan, _) => {
                self.classify_change(scan.image(), true, false) == TargetChange::Replace
            }
            _ => reset_scan,
        };
        if reset_pointers && self.has_unsaved_pointers() {
            dirty.push("指针结果");
        }
        if exiting && self.has_unsaved_structure() {
            dirty.push("结构布局");
        }
        if exiting && self.has_unsaved_extensions() {
            dirty.push("脚本");
        }
        if exiting && self.has_unsaved_debugger() {
            dirty.push("调试轨迹");
        }
        let mut messages = Vec::new();
        if !dirty.is_empty() {
            messages.push(format!("继续会丢失{}中未保存的内容。", dirty.join("、")));
        }
        if source && self.live.as_ref().is_some_and(LiveSession::pending) {
            messages.push("协作写入还未确认，目标程序仍可能处理该请求。".into());
        }
        messages.join("\n")
    }

    pub(crate) fn request_change(&mut self, request: Confirmation) {
        if self.confirmation.is_some() {
            self.error("请先处理现有确认。");
        } else if matches!(request, Confirmation::Overwrite(..))
            || !self.losses(&request).is_empty()
        {
            self.confirmation = Some(request);
        } else {
            self.apply_change(request);
        }
    }

    pub(crate) fn request_close(&mut self, ctx: &egui::Context) {
        if self.file_job.is_some() || self.structure_job_running() || self.native_dialog.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.notice("请等待文件操作完成。");
        } else if self.modal_open() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.notice("请先关闭当前对话框。");
        } else if !self.losses(&Confirmation::Close).is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirmation = Some(Confirmation::Close);
        }
    }

    pub(crate) fn apply_change(&mut self, request: Confirmation) {
        use Confirmation::*;
        match request {
            StartTutorial | ResetTutorial => self.start_tutorial(),
            ReplaceSnapshot {
                image,
                path,
                preserve_scan,
            } => self.open_loaded_snapshot(image, path, preserve_scan),
            ReplaceDerived {
                image,
                path,
                label,
                jump,
            } => {
                self.replace_target(image, path, false);
                self.origin_label = Some(label.clone());
                if let Some(address) = jump {
                    self.open_memory_at(address);
                    self.notice(format!("已载入 {label} · 定位到 {address:08X}"));
                } else {
                    self.tab = Tab::Scan;
                    self.notice(format!("已载入 {label}"));
                }
            }
            ReplaceWithLive(session) => self.replace_with_live(*session),
            ReplaceWorkspace(workspace, path) => self.install_workspace(*workspace, path),
            ReplaceScanSession(scan, path) => self.open_scan_session(scan, path),
            ReplaceTable(import, path) => self.open_loaded_table(import, path),
            NewTable => {
                self.use_table(TableImport::default(), None);
                self.notice("已新建地址表");
            }
            ExampleTable(table) => {
                self.use_table(
                    TableImport {
                        table,
                        warnings: Vec::new(),
                    },
                    None,
                );
                self.notice("已载入 6 项示例，选择条目即可查看或修改练习快照。");
            }
            CloseTarget => {
                self.scanner.clear();
                self.editor = None;
                self.active_path = None;
                self.workspace_path = None;
                self.origin_label = None;
                self.tutorial = None;
                self.live = None;
                self.target_changed(TargetChange::Replace);
                self.tab = Tab::Scan;
                self.notice("已关闭数据源，保留地址表。");
            }
            DisconnectLive => self.disconnect_live(),
            Overwrite(task, path) => self.save_document(task, path, true),
            Close => self.allow_close = true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::{Demo, Patch, Result};
    use std::{
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn dirty_table_is_preserved_across_source_changes_and_abandoning_a_table_is_guarded()
    -> Result<()> {
        let mut app = Studio::default();
        let demo = Demo::new()?;
        app.request_change(Confirmation::ExampleTable(demo.table()?));
        app.mark_table_dirty();
        app.request_change(Confirmation::StartTutorial);
        assert!(app.tutorial.is_some());
        assert_eq!(app.table.entries.len(), 6);
        assert!(app.table_dirty);
        assert!(app.losses(&Confirmation::CloseTarget).is_empty());
        assert!(app.losses(&Confirmation::Close).contains("地址表"));
        app.request_change(Confirmation::NewTable);
        assert!(matches!(app.confirmation, Some(Confirmation::NewTable)));
        assert_eq!(app.table.entries.len(), 6);
        app.confirmation = None;
        app.request_change(Confirmation::CloseTarget);
        assert!(app.snapshot().is_none());
        assert_eq!(app.table.entries.len(), 6);
        assert!(app.table_dirty);
        Ok(())
    }

    #[test]
    fn a_compatible_snapshot_keeps_the_scan_but_never_replaces_unsaved_bytes_silently() -> Result<()>
    {
        let mut app = Studio::default();
        app.start_tutorial();
        app.start_scan();
        let ctx = egui::Context::default();
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.scanner.running() {
            assert!(Instant::now() < deadline, "scanner timed out");
            app.poll_scan(&ctx);
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.scanner.result().map(Search::len), Some(6));
        assert!(app.losses(&Confirmation::CloseTarget).contains("扫描页"));
        let request = || -> Result<Confirmation> {
            Ok(Confirmation::ReplaceSnapshot {
                image: Demo::new()?.damaged().clone(),
                path: PathBuf::from("damaged.bin"),
                preserve_scan: true,
            })
        };
        assert!(app.losses(&request()?).is_empty());
        app.apply_patches(vec![Patch {
            address: Demo::HEALTH,
            bytes: 101u32.to_le_bytes().to_vec(),
        }])?;
        app.request_change(request()?);
        let pending = app.confirmation.take().expect("dirty source guarded");
        assert!(app.losses(&pending).contains("快照"));
        assert_eq!(
            app.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            101u32.to_le_bytes()
        );
        app.apply_change(pending);
        assert_eq!(
            app.snapshot().unwrap().read(Demo::HEALTH, 4)?,
            73u32.to_le_bytes()
        );
        assert_eq!(app.scanner.result().map(Search::len), Some(6));
        assert!(app.tutorial.is_none());
        assert!(!app.snapshot_dirty());
        Ok(())
    }
    #[test]
    fn dump_navigation_occurs_only_after_approval_and_checks_the_range() -> Result<()> {
        let mut app = Studio::default();
        app.start_tutorial();
        app.apply_patches(vec![Patch {
            address: Demo::HEALTH,
            bytes: 999u32.to_le_bytes().to_vec(),
        }])?;
        app.tab = Tab::Analysis;
        let segment = Snapshot::new(0x2000, vec![1, 2, 3])?;
        app.request_snapshot_at(segment.clone(), "段 A".into(), 0x2003);
        assert!(app.confirmation.is_none());
        assert!(app.status.is_error);
        app.request_snapshot_at(segment, "段 A".into(), 0x2002);
        assert_eq!(app.tab, Tab::Analysis);
        assert!(app.jump_address.is_none());
        assert_eq!(app.snapshot().unwrap().base(), Demo::BASE);
        let request = app.confirmation.take().unwrap();
        app.apply_change(request);
        assert_eq!(app.tab, Tab::Memory);
        assert_eq!(app.jump_address, Some(0x2002));
        assert_eq!(app.snapshot().unwrap().base(), 0x2000);
        Ok(())
    }
}
