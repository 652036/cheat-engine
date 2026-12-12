use crate::{
    Confirmation, Studio, Tab, egui, invalid,
    theme::{self, ACCENT, AMBER, ERROR, INK, LINE, MUTED, SOFT, primary, quiet},
};
use ce_core::{
    Editor, Error, LiveClient, LiveState, Patch, Result, Search, Snapshot, Table, TableImport,
};
use egui::{
    Align, Id, Key, Layout, Modal, RichText, ScrollArea, Sense, TextEdit, Ui, UiBuilder, Vec2,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

const LIVE_INTERVAL: Duration = Duration::from_millis(420);
const ACK_WAIT: Duration = Duration::from_secs(8);
const MAX_DIRECTORY_ENTRIES: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileTask {
    OpenSnapshot,
    OpenNext,
    SaveSnapshot,
    OpenScanSession,
    SaveScanSession,
    ImportTable,
    ExportTable,
    ConnectLive,
    OpenAnalysis,
    ImportStructure,
    ExportStructure,
    OpenPointerComparison,
}

impl FileTask {
    const fn title(self) -> &'static str {
        match self {
            Self::OpenSnapshot => "打开快照",
            Self::OpenNext => "载入下一份快照",
            Self::SaveSnapshot => "另存快照",
            Self::OpenScanSession => "打开扫描会话",
            Self::SaveScanSession => "保存扫描会话",
            Self::ImportTable => "导入地址表",
            Self::ExportTable => "导出地址表",
            Self::ConnectLive => "连接协作缓冲区",
            Self::OpenAnalysis => "选择分析文件",
            Self::ImportStructure => "导入结构布局",
            Self::ExportStructure => "导出结构布局",
            Self::OpenPointerComparison => "打开指针对比快照",
        }
    }

    const fn save(self) -> bool {
        matches!(
            self,
            Self::SaveSnapshot | Self::ExportTable | Self::SaveScanSession | Self::ExportStructure
        )
    }

    const fn needs_base(self) -> bool {
        matches!(self, Self::OpenSnapshot | Self::OpenNext)
    }

    const fn extension(self) -> Option<&'static str> {
        match self {
            Self::ExportTable => Some("CT"),
            Self::SaveScanSession => Some("cescan"),
            Self::ExportStructure => Some("CSX"),
            _ => None,
        }
    }

    const fn confirm_label(self) -> &'static str {
        match self {
            Self::SaveSnapshot
            | Self::ExportTable
            | Self::SaveScanSession
            | Self::ExportStructure => "保存到此处",
            Self::ImportTable => "导入 CT",
            Self::ImportStructure => "导入布局",
            Self::ConnectLive => "连接",
            _ => "打开文件",
        }
    }
}

struct DirectoryItem {
    path: PathBuf,
    label: String,
    directory: bool,
}

pub(super) struct FileDialog {
    task: FileTask,
    directory: PathBuf,
    items: Vec<DirectoryItem>,
    path_input: String,
    selected: Option<PathBuf>,
    base_input: String,
    error: Option<String>,
    refreshed_at: Option<Instant>,
    truncated: bool,
}

impl FileDialog {
    fn new(task: FileTask, directory: PathBuf, path_input: String, base_input: String) -> Self {
        Self {
            task,
            directory,
            items: Vec::new(),
            path_input,
            selected: None,
            base_input,
            error: None,
            refreshed_at: None,
            truncated: false,
        }
    }

    fn refresh(&mut self) {
        self.items.clear();
        self.truncated = false;
        self.refreshed_at = Some(Instant::now());
        match fs::read_dir(&self.directory) {
            Ok(items) => {
                for item in items.flatten() {
                    if self.items.len() == MAX_DIRECTORY_ENTRIES {
                        self.truncated = true;
                        break;
                    }
                    self.items.push(DirectoryItem {
                        path: item.path(),
                        label: item.file_name().to_string_lossy().into_owned(),
                        directory: item.file_type().is_ok_and(|ty| ty.is_dir()),
                    });
                }
                self.items.sort_unstable_by(|a, b| {
                    b.directory
                        .cmp(&a.directory)
                        .then_with(|| a.label.cmp(&b.label))
                });
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("无法读取此文件夹 · {error}"));
            }
        }
    }

    fn change_directory(&mut self, directory: PathBuf) {
        self.directory = directory;
        self.selected = None;
        if !self.task.save() {
            self.path_input.clear();
        }
        self.refresh();
    }

    fn resolve_path(&self) -> Result<PathBuf> {
        if let Some(path) = &self.selected {
            return Ok(path.clone());
        }
        let text = self.path_input.trim();
        if text.is_empty() {
            return Err(invalid("请输入文件路径。"));
        }
        let path = Path::new(text);
        let mut absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.directory.join(path)
        };
        if absolute.extension().is_none()
            && !absolute.is_dir()
            && let Some(extension) = self.task.extension()
        {
            absolute.set_extension(extension);
        }
        Ok(absolute)
    }

    fn base(&self) -> Result<u64> {
        if self.task.needs_base() {
            ce_core::parse_address(&self.base_input)
        } else {
            Ok(0)
        }
    }
}

pub(super) struct NativeDialog {
    receiver: Receiver<Option<PathBuf>>,
}

enum DialogAction {
    Accept(PathBuf, u64),
    Native(FileTask),
    Cancel,
}

enum FileEvent {
    Snapshot(Snapshot, PathBuf, bool),
    SavedSnapshot(PathBuf),
    ScanSession(Search, PathBuf),
    SavedScanSession(PathBuf),
    Table(TableImport, PathBuf),
    SavedTable(PathBuf),
    Live(Box<LiveSession>),
    Overwrite(FileTask, PathBuf),
}

pub(super) struct FileJob {
    receiver: Receiver<Result<FileEvent>>,
    description: &'static str,
}

enum LiveWrite {
    Sending(Receiver<Result<u64>>),
    Waiting {
        request_id: u64,
        warn_at: Option<Instant>,
    },
}

pub(super) struct LiveSession {
    client: LiveClient,
    state: LiveState,
    name: PathBuf,
    next_poll: Instant,
    receiver: Option<Receiver<Result<LiveState>>>,
    pending: Option<LiveWrite>,
    readable: bool,
}

impl LiveSession {
    pub(super) fn can_submit(&self) -> bool {
        self.readable && self.pending.is_none() && !self.read_only()
    }

    pub(super) fn read_only(&self) -> bool {
        !self.client.can_submit() || self.state.writable.is_empty()
    }

    pub(super) fn can_write_range(&self, address: u64, len: usize) -> bool {
        len > 0
            && address.checked_add(len as u64 - 1).is_some_and(|last| {
                self.state.writable.iter().any(|range| {
                    range.len > 0
                        && address >= range.address
                        && range
                            .address
                            .checked_add(range.len as u64 - 1)
                            .is_some_and(|end| last <= end)
                })
            })
    }

    pub(super) fn generation(&self) -> u64 {
        self.state.generation
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn name(&self) -> &Path {
        &self.name
    }

    pub(super) fn ready(&self) -> bool {
        self.readable
    }

    pub(super) fn write_ranges(&self) -> usize {
        self.state.writable.len()
    }

    fn refresh(&mut self) {
        self.next_poll = Instant::now();
    }
}

impl Studio {
    pub(crate) fn open_file_dialog(&mut self, task: FileTask) {
        if self.file_job.is_some() || self.structure_job_running() || self.modal_open() {
            return;
        }
        let snapshot = self.snapshot();
        if matches!(task, FileTask::SaveSnapshot | FileTask::OpenNext) && snapshot.is_none() {
            self.error("请先打开快照。");
            return;
        }
        let base = match task {
            FileTask::OpenNext => snapshot.map_or(0, Snapshot::base),
            _ => 0,
        };
        let path_input = match task {
            FileTask::SaveSnapshot => self.active_path.as_ref().map_or_else(
                || "snapshot.bin".to_owned(),
                |path| {
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                    format!("{stem}-edited.bin")
                },
            ),
            FileTask::ExportTable => "addresses.CT".to_owned(),
            FileTask::SaveScanSession => "scan.cescan".to_owned(),
            FileTask::ExportStructure => "structure.CSX".to_owned(),
            _ => String::new(),
        };
        self.file_dialog = Some(FileDialog::new(
            task,
            self.file_directory.clone(),
            path_input,
            format!("{base:X}"),
        ));
    }

    pub(super) fn file_dialog_ui(&mut self, ctx: &egui::Context) {
        if let Some(dialog) = self.file_dialog.as_mut() {
            if dialog.refreshed_at.is_none() {
                dialog.refresh();
            }
            if self.native_dialog.is_some() {
                Modal::new(Id::new("native-file")).show(ctx, |ui| {
                    ui.set_min_width(340.0);
                    theme::section(ui, "正在选择文件");
                    ui.label(theme::muted("请在系统文件窗口中选择路径。"));
                    ui.spinner();
                });
                return;
            }
            let response =
                Modal::new(Id::new("file-browser")).show(ctx, |ui| draw_dialog(ui, dialog));
            let action = if response.should_close() {
                Some(DialogAction::Cancel)
            } else {
                response.inner
            };
            match action {
                Some(DialogAction::Cancel) => self.file_dialog = None,
                Some(DialogAction::Native(task)) => self.start_native_dialog(task),
                Some(DialogAction::Accept(path, base)) => {
                    let task = dialog.task;
                    if let Some(parent) = path.parent() {
                        self.file_directory = parent.to_owned();
                    }
                    self.file_dialog = None;
                    self.execute_file_task(task, path, base);
                }
                None => {}
            }
        }
    }

    fn start_native_dialog(&mut self, task: FileTask) {
        let Some(folder) = self.file_dialog.as_ref() else {
            return;
        };
        let directory = folder.directory.clone();
        let file_name = folder.path_input.clone();
        let (sender, receiver) = channel();
        let spawn = thread::Builder::new()
            .name("system-file-dialog".into())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new()
                    .set_title(task.title())
                    .set_directory(directory);
                if matches!(task, FileTask::ImportTable | FileTask::ExportTable) {
                    dialog = dialog.add_filter("Cheat Engine 地址表", &["CT", "ct"]);
                } else if matches!(task, FileTask::OpenScanSession | FileTask::SaveScanSession) {
                    dialog = dialog.add_filter("Cheat Engine 扫描会话", &["cescan"]);
                } else if task == FileTask::ImportStructure {
                    dialog =
                        dialog.add_filter("Cheat Engine 结构布局", &["CSX", "csx", "CT", "ct"]);
                } else if task == FileTask::ExportStructure {
                    dialog = dialog.add_filter("Cheat Engine 结构布局", &["CSX", "csx"]);
                }
                if task.save() && !file_name.is_empty() {
                    dialog = dialog.set_file_name(file_name);
                }
                let path = if task.save() {
                    dialog.save_file()
                } else {
                    dialog.pick_file()
                };
                let _ = sender.send(path);
            });
        match spawn {
            Ok(_) => self.native_dialog = Some(NativeDialog { receiver }),
            Err(error) => self.error(format!("无法打开系统文件窗口 · {error}")),
        }
    }

    pub(super) fn poll_native_dialog(&mut self) {
        let Some(native) = self.native_dialog.as_ref() else {
            return;
        };
        let result = match native.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.error("系统文件窗口未返回路径。");
                None
            }
        };
        self.native_dialog = None;
        if let Some(dialog) = self.file_dialog.as_mut() {
            if let Some(path) = result {
                dialog.path_input = path.to_string_lossy().into_owned();
                dialog.selected = (dialog.task.extension().is_none() || path.extension().is_some())
                    .then_some(path);
                dialog.error = None;
            } else {
                dialog.error = Some("系统窗口未返回路径。可在这里选择文件或输入路径。".to_owned());
            }
        }
    }

    fn execute_file_task(&mut self, task: FileTask, path: PathBuf, base: u64) {
        match task {
            FileTask::OpenSnapshot => self.load_snapshot(path, base, false),
            FileTask::OpenNext => self.load_snapshot(path, base, true),
            FileTask::ImportTable => {
                self.file_worker("正在读取地址表", move || {
                    Ok(FileEvent::Table(Table::load(&path)?, path))
                });
            }
            FileTask::OpenScanSession => {
                self.file_worker("正在读取扫描会话", move || {
                    Ok(FileEvent::ScanSession(Search::load(&path)?, path))
                });
            }
            FileTask::SaveSnapshot | FileTask::ExportTable | FileTask::SaveScanSession => {
                self.save_document(task, path, false)
            }
            FileTask::ConnectLive => self.connect_live(path),
            FileTask::OpenAnalysis => {
                self.tab = Tab::Analysis;
                self.load_analysis_file(path);
            }
            FileTask::ImportStructure => self.load_structure_file(path),
            FileTask::ExportStructure => self.save_structure_file(path, false),
            FileTask::OpenPointerComparison => self.load_pointer_comparison_file(path),
        }
    }

    pub(super) fn load_snapshot(&mut self, path: PathBuf, base: u64, preserve_scan: bool) {
        self.file_worker("正在读取快照", move || {
            let image = Snapshot::load(&path, base)?;
            Ok(FileEvent::Snapshot(image, path, preserve_scan))
        });
    }

    pub(super) fn connect_live(&mut self, path: PathBuf) {
        self.file_worker("正在连接协作缓冲区", move || {
            let client = LiveClient::connect(&path)?;
            let state = client.read()?;
            Ok(FileEvent::Live(Box::new(LiveSession {
                client,
                state,
                name: path,
                next_poll: Instant::now() + LIVE_INTERVAL,
                receiver: None,
                pending: None,
                readable: true,
            })))
        });
    }

    pub(super) fn disconnect_live(&mut self) {
        if let Some(session) = self.live.take() {
            let path = file_label(session.name());
            self.target_changed();
            self.notice(format!("已断开 {path}，保留最后一份快照。"));
        }
    }

    pub(super) fn replace_with_live(&mut self, session: LiveSession) {
        self.replace_target(session.state.snapshot.clone(), None, false);
        let status = if session.read_only() {
            "已以只读方式连接协作缓冲区。".to_owned()
        } else {
            format!("协作缓冲区已连接 · {} 个可写区间", session.write_ranges())
        };
        self.live = Some(session);
        self.tab = Tab::Scan;
        self.notice(status);
    }

    pub(super) fn open_loaded_snapshot(
        &mut self,
        image: Snapshot,
        path: PathBuf,
        preserve_scan: bool,
    ) {
        let label = file_label(&path);
        self.replace_target(image, Some(path), preserve_scan);
        self.tab = Tab::Scan;
        if preserve_scan {
            self.notice(format!("已载入对比快照 {label} · 可以继续扫描"));
        } else {
            self.notice(format!("已载入快照 {label}"));
        }
    }

    pub(super) fn open_scan_session(&mut self, scan: Search, path: PathBuf) {
        self.replace_target(scan.image().clone(), Some(path.clone()), false);
        self.scanner.resume(scan);
        self.tab = Tab::Scan;
        self.notice(format!("已打开离线扫描会话 {}", file_label(&path)));
    }

    pub(super) fn open_loaded_table(&mut self, imported: TableImport, path: PathBuf) {
        let label = file_label(&path);
        self.table = imported.table;
        self.table_path = Some(path);
        self.table_dirty = false;
        self.table_changed();
        self.warnings = imported.warnings;
        self.show_warnings = !self.warnings.is_empty();
        self.tab = Tab::Table;
        if self.warnings.is_empty() {
            self.notice(format!("已导入 {label}"));
        } else {
            self.notice(format!(
                "已导入 {label} · {} 项导入提示",
                self.warnings.len()
            ));
        }
    }

    pub(crate) fn confirm_overwrite(&mut self, task: FileTask, path: PathBuf) {
        self.confirmation = Some(Confirmation::Overwrite(task, path));
    }

    pub(super) fn save_document(&mut self, task: FileTask, path: PathBuf, overwrite: bool) {
        match task {
            FileTask::SaveSnapshot => {
                let Some(image) = self.snapshot().cloned() else {
                    self.error("请先打开快照。");
                    return;
                };
                self.file_worker("正在保存快照", move || {
                    match image.save(&path, overwrite) {
                        Ok(()) => Ok(FileEvent::SavedSnapshot(path)),
                        Err(error) if !overwrite && already_exists(&error) => {
                            Ok(FileEvent::Overwrite(task, path))
                        }
                        Err(error) => Err(error),
                    }
                });
            }
            FileTask::SaveScanSession => {
                let Some(scan) = self.scanner.result().cloned() else {
                    self.error("请先完成一次扫描。");
                    return;
                };
                self.file_worker("正在保存扫描会话", move || {
                    match scan.save(&path, overwrite) {
                        Ok(()) => Ok(FileEvent::SavedScanSession(path)),
                        Err(error) if !overwrite && already_exists(&error) => {
                            Ok(FileEvent::Overwrite(task, path))
                        }
                        Err(error) => Err(error),
                    }
                });
            }
            FileTask::ExportTable => {
                let table = self.table.clone();
                self.file_worker("正在写入地址表", move || {
                    match table.save(&path, overwrite) {
                        Ok(()) => Ok(FileEvent::SavedTable(path)),
                        Err(error) if !overwrite && already_exists(&error) => {
                            Ok(FileEvent::Overwrite(task, path))
                        }
                        Err(error) => Err(error),
                    }
                });
            }
            FileTask::ExportStructure => self.save_structure_file(path, overwrite),
            _ => unreachable!("only save tasks can write document files"),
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
        let replacing_armed =
            self.snapshot_dirty() || self.live.as_ref().is_some_and(LiveSession::pending);
        match result {
            Ok(FileEvent::Snapshot(image, path, preserve_scan)) => {
                if preserve_scan && !self.scanner.matches_layout(&image) {
                    self.error("对比快照必须与扫描结果具有相同的基址和字节数。");
                } else if replacing_armed {
                    self.confirmation = Some(Confirmation::ReplaceSnapshot {
                        image,
                        path,
                        preserve_scan,
                    });
                } else {
                    self.open_loaded_snapshot(image, path, preserve_scan);
                }
            }
            Ok(FileEvent::SavedSnapshot(path)) => {
                if self.live.is_none() {
                    self.active_path = Some(path.clone());
                    if let Some(editor) = self.editor.as_mut() {
                        editor.mark_clean();
                    }
                }
                self.notice(format!("已保存快照 {}", file_label(&path)));
            }
            Ok(FileEvent::ScanSession(scan, path)) => {
                if replacing_armed {
                    self.confirmation = Some(Confirmation::ReplaceScanSession(scan, path));
                } else {
                    self.open_scan_session(scan, path);
                }
            }
            Ok(FileEvent::SavedScanSession(path)) => {
                self.notice(format!("已保存扫描会话 {}", file_label(&path)));
            }
            Ok(FileEvent::Table(imported, path)) => {
                if self.table_dirty {
                    self.confirmation = Some(Confirmation::ReplaceTable(imported, path));
                } else {
                    self.open_loaded_table(imported, path);
                }
            }
            Ok(FileEvent::SavedTable(path)) => {
                self.table_path = Some(path.clone());
                self.table_dirty = false;
                self.notice(format!("已导出 {}", file_label(&path)));
            }
            Ok(FileEvent::Live(session)) => {
                if replacing_armed {
                    self.confirmation = Some(Confirmation::ReplaceWithLive(session));
                } else {
                    self.replace_with_live(*session);
                }
            }
            Ok(FileEvent::Overwrite(task, path)) => {
                self.confirm_overwrite(task, path);
            }
            Err(error) => self.error(format!("{description}失败 · {error}")),
        }
    }

    pub(super) fn submit_live(&mut self, patches: &[Patch]) -> Result<bool> {
        let session = self
            .live
            .as_mut()
            .ok_or_else(|| invalid("请先连接协作缓冲区。"))?;
        if patches.is_empty() {
            return Ok(false);
        }
        if patches
            .iter()
            .any(|patch| !session.can_write_range(patch.address, patch.bytes.len()))
        {
            return Err(invalid("编辑范围超出目标程序允许的可写区间。"));
        }
        let client = session.client.clone();
        let generation = session.state.generation;
        let patches = patches.to_vec();
        let (sender, receiver) = channel();
        thread::Builder::new()
            .name("cooperative-write".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_millis(300);
                let result = loop {
                    match client.submit(generation, &patches) {
                        Err(Error::Io(error))
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(18))
                        }
                        result => break result,
                    }
                };
                let _ = sender.send(result);
            })?;
        session.pending = Some(LiveWrite::Sending(receiver));
        self.notice("正在提交协作写入请求。");
        Ok(true)
    }

    pub(super) fn poll_live(&mut self, ctx: &egui::Context) {
        let Some(session) = self.live.as_mut() else {
            return;
        };
        let now = Instant::now();
        let mut status = match session.pending.as_mut() {
            Some(LiveWrite::Sending(receiver)) => match receiver.try_recv() {
                Ok(Ok(request_id)) => {
                    session.pending = Some(LiveWrite::Waiting {
                        request_id,
                        warn_at: Some(now + ACK_WAIT),
                    });
                    session.refresh();
                    Some(Ok("写入请求已提交，等待目标程序确认。".to_owned()))
                }
                Ok(Err(error)) => {
                    session.pending = None;
                    session.refresh();
                    Some(Err(format!("无法提交协作写入 · {error}")))
                }
                Err(TryRecvError::Disconnected) => {
                    session.pending = None;
                    session.refresh();
                    Some(Err("协作写入未返回处理结果。".to_owned()))
                }
                Err(TryRecvError::Empty) => None,
            },
            Some(LiveWrite::Waiting { warn_at, .. })
                if warn_at.is_some_and(|limit| now >= limit) =>
            {
                *warn_at = None;
                Some(Err(
                    "目标程序尚未确认写入。可继续等待或断开连接。".to_owned()
                ))
            }
            _ => None,
        };
        if let Some(receiver) = session.receiver.as_ref() {
            match receiver.try_recv() {
                Ok(result) => {
                    session.receiver = None;
                    match result {
                        Ok(state) => {
                            if !state.snapshot.same_layout(&session.state.snapshot) {
                                let session = self.live.take().expect("live session is present");
                                self.replace_target(state.snapshot, None, false);
                                self.error(format!(
                                    "协作缓冲区的地址范围已变化。已保留最后一份快照，请重新连接 {}。",
                                    file_label(&session.name)
                                ));
                                return;
                            }
                            if state.generation != session.state.generation || !session.readable {
                                self.editor = Some(Editor::new(state.snapshot.clone()));
                            }
                            if let Some(LiveWrite::Waiting { request_id, .. }) = session.pending
                                && let Some(receipt) = &state.receipt
                                && receipt.request_id >= request_id
                            {
                                session.pending = None;
                                status = Some(if receipt.request_id > request_id {
                                    Err("读到较新的写入回执，无法确认原请求的结果。".to_owned())
                                } else if receipt.accepted {
                                    Ok("协作缓冲区已确认写入。".to_owned())
                                } else {
                                    Err("目标程序拒绝了写入请求。".to_owned())
                                });
                            }
                            session.state = state;
                            session.readable = true;
                        }
                        Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => {
                            if session.readable {
                                status = Some(Err(format!("协作缓冲区暂不可读 · {error}")));
                            }
                            session.readable = false;
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    session.receiver = None;
                    session.readable = false;
                    status = Some(Err("协作缓冲区读取已中断。".to_owned()));
                }
            }
        }
        if session.receiver.is_none() && now >= session.next_poll {
            let client = session.client.clone();
            let (sender, receiver) = channel();
            match thread::Builder::new()
                .name("cooperative-read".into())
                .spawn(move || {
                    let _ = sender.send(client.read());
                }) {
                Ok(_) => session.receiver = Some(receiver),
                Err(error) => {
                    session.readable = false;
                    status = Some(Err(format!("无法更新协作缓冲区 · {error}")));
                }
            }
            session.next_poll = now + LIVE_INTERVAL;
        }
        if session.receiver.is_some() || matches!(session.pending, Some(LiveWrite::Sending(_))) {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else {
            ctx.request_repaint_after(session.next_poll.saturating_duration_since(now));
        }
        match status {
            Some(Ok(notice)) => self.notice(notice),
            Some(Err(error)) => self.error(error),
            None => {}
        }
    }
}

fn draw_dialog(ui: &mut Ui, dialog: &mut FileDialog) -> Option<DialogAction> {
    ui.set_width(ui.ctx().content_rect().width().clamp(360.0, 620.0) - 22.0);
    ui.label(theme::heading(dialog.task.title(), 22.0));
    match dialog.task {
        FileTask::ConnectLive => {
            ui.label(theme::muted("请选择由目标程序主动发布的协作缓冲区文件。"));
        }
        FileTask::SaveScanSession => {
            ui.label(theme::muted(
                "会话文件包含所选轮次的扫描结果和当时的原始快照字节。",
            ));
        }
        FileTask::OpenScanSession => {
            ui.label(theme::muted("从文件恢复离线快照和已完成的扫描结果。"));
        }
        FileTask::ImportStructure => {
            ui.label(theme::muted("选择包含结构布局的 .CSX 或 .CT 文件。"));
        }
        _ => {}
    }
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                dialog.directory.parent().is_some(),
                egui::Button::new("↑ 上一级"),
            )
            .clicked()
            && let Some(directory) = dialog.directory.parent().map(Path::to_owned)
        {
            dialog.change_directory(directory);
        }
        if quiet(ui, "刷新").clicked() {
            dialog.refresh();
        }
        let path = dialog.directory.to_string_lossy();
        ui.add(
            egui::Label::new(theme::mono(path.as_ref()).color(MUTED))
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(path);
    });
    let mut open = None;
    let mut new_directory = None;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0_f32, LINE))
        .corner_radius(7)
        .inner_margin(egui::Margin::same(5))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt(("file-list", &dialog.directory))
                .max_height(218.0)
                .min_scrolled_height(180.0)
                .auto_shrink([false, false])
                .show_rows(ui, 24.0, dialog.items.len(), |ui, indices| {
                    for index in indices {
                        let item = &dialog.items[index];
                        let selected = dialog.selected.as_ref() == Some(&item.path);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.0),
                            Sense::click(),
                        );
                        if selected || response.hovered() {
                            ui.painter().rect_filled(rect, 5, SOFT);
                        }
                        let color = if item.directory { ACCENT } else { INK };
                        let prefix = if item.directory { "▸" } else { "·" };
                        let label = RichText::new(format!(
                            "{prefix}  {}",
                            theme::preview(&item.label, 120)
                        ))
                        .color(color);
                        let mut child = ui.new_child(
                            UiBuilder::new()
                                .max_rect(rect.shrink2(Vec2::new(8.0, 0.0)))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        child.add(
                            egui::Label::new(label)
                                .truncate()
                                .show_tooltip_when_elided(false),
                        );
                        let response = response.on_hover_text(theme::preview(&item.label, 180));
                        if response.double_clicked() {
                            if item.directory {
                                new_directory = Some(item.path.clone());
                            } else if !dialog.task.save() {
                                open = Some(item.path.clone());
                            }
                        }
                        if response.clicked() && !item.directory {
                            dialog.path_input = item.label.clone();
                            dialog.selected = Some(item.path.clone());
                        }
                    }
                    if dialog.items.is_empty() {
                        ui.label(theme::muted("此文件夹为空"));
                    }
                });
        });
    if let Some(directory) = new_directory {
        dialog.change_directory(directory);
    }
    if dialog.truncated {
        ui.label(
            RichText::new("文件夹内容较多，可直接输入完整路径。")
                .small()
                .color(AMBER),
        );
    }
    ui.horizontal(|ui| {
        ui.label("路径");
        let response =
            ui.add(TextEdit::singleline(&mut dialog.path_input).desired_width(f32::INFINITY));
        if response.changed() {
            dialog.selected = None;
        }
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            match dialog.resolve_path() {
                Ok(path) => open = Some(path),
                Err(error) => dialog.error = Some(error.to_string()),
            }
        }
    });
    if dialog.task.needs_base() {
        ui.horizontal(|ui| {
            ui.label("基址（十六进制）");
            ui.add(
                TextEdit::singleline(&mut dialog.base_input)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(165.0)
                    .hint_text("0"),
            );
            ui.label(theme::muted("例如 10000000").small());
        });
    }
    if let Some(error) = &dialog.error {
        ui.label(RichText::new(error).small().color(ERROR));
    }
    let mut action = None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if quiet(ui, "系统文件窗口…").clicked() {
            action = Some(DialogAction::Native(dialog.task));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary(ui, dialog.task.confirm_label()).clicked() {
                match dialog.resolve_path() {
                    Ok(path) => open = Some(path),
                    Err(error) => dialog.error = Some(error.to_string()),
                }
            }
            if quiet(ui, "取消").clicked() {
                action = Some(DialogAction::Cancel);
            }
        });
    });
    if let Some(path) = open {
        if path.is_dir() {
            dialog.change_directory(path);
        } else if !dialog.task.save() && !path.is_file() {
            dialog.error = Some("找不到该文件，请检查路径。".to_owned());
        } else {
            match dialog.base() {
                Ok(base) => action = Some(DialogAction::Accept(path, base)),
                Err(_) => dialog.error = Some("请输入有效的十六进制基址。".to_owned()),
            }
        }
    }
    action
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

    #[test]
    fn file_paths_keep_the_folder_and_add_a_default_ct_extension() -> Result<()> {
        let directory = std::env::current_dir()?;
        let dialog = FileDialog::new(
            FileTask::ExportTable,
            directory.clone(),
            "练习地址".to_owned(),
            "0".to_owned(),
        );
        assert_eq!(dialog.resolve_path()?, directory.join("练习地址.CT"));
        Ok(())
    }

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

    #[test]
    fn cooperative_edit_changes_the_snapshot_only_after_the_host_acknowledges() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("live.cebuf");
        let mut host = ce_core::LiveHost::create(
            &path,
            Snapshot::new(0x40, vec![1, 2, 3])?,
            vec![ce_core::LiveRange {
                address: 0x41,
                len: 1,
            }],
        )?;
        let mut studio = Studio::default();
        let ctx = egui::Context::default();
        studio.connect_live(path);
        let deadline = Instant::now() + Duration::from_secs(3);
        while studio.file_job.is_some() {
            studio.poll_file_job();
            assert!(Instant::now() < deadline, "connection was never returned");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(studio.can_write_range(0x41, 1));
        assert!(!studio.can_write_range(0x40, 1));
        assert!(!studio.can_write_range(0x41, 2));
        assert!(studio.apply_patches(vec![Patch {
            address: 0x41,
            bytes: vec![42],
        }])?);
        assert!(!studio.can_write_range(0x41, 1));
        assert_eq!(studio.snapshot().unwrap().read(0x41, 1)?, &[2]);

        while studio.live.as_ref().is_some_and(LiveSession::pending) {
            studio.poll_live(&ctx);
            match host.poll() {
                Ok(_) => {}
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
            assert!(
                Instant::now() < deadline,
                "host acknowledgement was never returned"
            );
            thread::sleep(Duration::from_millis(8));
        }
        assert_eq!(studio.snapshot().unwrap().read(0x41, 1)?, &[42]);
        assert!(studio.can_write_range(0x41, 1));
        assert!(!studio.snapshot_dirty());
        Ok(())
    }
}
