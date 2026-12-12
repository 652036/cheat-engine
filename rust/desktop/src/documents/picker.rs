mod directory;
use super::FileTask;
use crate::{
    Studio, egui, invalid,
    theme::{self, ACCENT, AMBER, ERROR, INK, LINE, MUTED, SOFT, primary, quiet},
};
use ce_core::{Result, Snapshot};
use egui::{
    Align, Id, Key, Layout, Modal, RichText, ScrollArea, Sense, TextEdit, Ui, UiBuilder, Vec2,
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::Duration,
};

pub(crate) struct FileDialog {
    task: FileTask,
    directory: PathBuf,
    items: Vec<directory::Item>,
    path_input: String,
    selected: Option<PathBuf>,
    last_clicked: Option<PathBuf>,
    base_input: String,
    error: Option<String>,
    listing: Option<directory::Listing>,
    initialized: bool,
    focus_path: bool,
    show_all: bool,
    include_workspace_bytes: bool,
}

impl FileDialog {
    fn new(task: FileTask, directory: PathBuf, path_input: String, base_input: String) -> Self {
        Self {
            task,
            directory,
            items: Vec::new(),
            path_input,
            selected: None,
            last_clicked: None,
            base_input,
            error: None,
            listing: None,
            initialized: false,
            focus_path: true,
            show_all: false,
            include_workspace_bytes: false,
        }
    }

    fn can_submit(&self) -> bool {
        self.task != FileTask::SaveScanWorkspace || self.include_workspace_bytes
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

pub(crate) struct NativeDialog {
    receiver: Receiver<Option<PathBuf>>,
}

enum DialogAction {
    Accept(PathBuf, u64),
    Native(FileTask),
    Cancel,
}

impl Studio {
    pub(crate) fn open_snapshot_picker_at(&mut self, path: &Path) {
        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| self.file_directory.clone(), Path::to_owned);
        let mut dialog = FileDialog::new(
            FileTask::OpenSnapshot,
            directory,
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            "0".into(),
        );
        dialog.selected = Some(path.to_owned());
        self.file_dialog = Some(dialog);
    }

    pub(crate) fn open_file_dialog(&mut self, task: FileTask) {
        // A legacy set has a header followed by one or more files selected
        // individually. Cancelling the child picker resumes the same draft.
        let can_select = match task {
            FileTask::ImportLegacyValues => self.imports_modal_open() && !self.shell_modal_open(),
            _ => !self.modal_open(),
        };
        if self.file_job.is_some() || self.structure_job_running() || !can_select {
            return;
        }
        let snapshot = self.snapshot();
        if matches!(
            task,
            FileTask::ImportLegacyPointers | FileTask::ImportLegacyScan
        ) {
            if snapshot.is_none() || self.live.is_some() {
                self.error("请先打开与原版 CE 结果对应的离线快照。");
                return;
            }
            if self.scanner.running() {
                self.error("请先完成或停止当前扫描。");
                return;
            }
        }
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
            FileTask::SaveScanWorkspace => self
                .workspace_path
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .unwrap_or(task.default_name())
                .to_owned(),
            FileTask::ExportTable if self.table_path.is_some() => {
                let path = self.table_path.as_ref().expect("checked table path");
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                if self.table.protected_source().is_some() {
                    format!("{stem}-data.CT")
                } else {
                    format!("{stem}.CT")
                }
            }
            _ => task.default_name().to_owned(),
        };
        self.file_dialog = Some(FileDialog::new(
            task,
            self.file_directory.clone(),
            path_input,
            format!("{base:X}"),
        ));
    }

    pub(crate) fn file_dialog_ui(&mut self, ctx: &egui::Context) {
        if let Some(dialog) = self.file_dialog.as_mut() {
            if !dialog.initialized {
                dialog.refresh();
            }
            dialog.poll();
            if dialog.listing.is_some() {
                ctx.request_repaint_after(Duration::from_millis(30));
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
                if !task.filters().is_empty() {
                    dialog = dialog
                        .add_filter(task.title(), task.filters())
                        .add_filter("所有文件", &["*"]);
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

    pub(crate) fn poll_native_dialog(&mut self) {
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
                if let Some(directory) = path.parent() {
                    dialog.change_directory(directory.to_path_buf());
                }
                dialog.path_input = path.to_string_lossy().into_owned();
                dialog.selected = (dialog.task.extension().is_none() || path.extension().is_some())
                    .then_some(path);
                dialog.error = None;
            } else {
                dialog.error = Some("系统窗口未返回路径。可在这里选择文件或输入路径。".to_owned());
            }
        }
    }
}

fn draw_dialog(ui: &mut Ui, dialog: &mut FileDialog) -> Option<DialogAction> {
    ui.set_width(ui.ctx().content_rect().width().clamp(360.0, 620.0) - 22.0);
    ui.label(theme::heading(dialog.task.title(), 16.0));
    let (go_up, refresh, focus_path) = ui.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::ALT, Key::ArrowUp),
            i.consume_key(egui::Modifiers::COMMAND, Key::R),
            i.consume_key(egui::Modifiers::COMMAND, Key::L),
        )
    });
    dialog.focus_path |= focus_path;
    match dialog.task {
        FileTask::ConnectLive => {
            ui.label(theme::muted("请选择由目标程序主动发布的协作缓冲区文件。"));
        }
        FileTask::SaveScanWorkspace => {
            ui.colored_label(
                AMBER,
                "工作区将包含当前快照、各轮次和参照的原始字节，可能含敏感内容。",
            );
            if ui
                .checkbox(
                    &mut dialog.include_workspace_bytes,
                    "我确认将这些内容保存到所选文件",
                )
                .changed()
            {
                dialog.error = None;
            }
        }
        FileTask::OpenScanWorkspace => {
            ui.label(theme::muted(
                "离线恢复扫描页、历史和参照。不会恢复协作连接或自动扫描。",
            ));
        }
        FileTask::SaveScanSession => {
            ui.label(theme::muted(
                "会话文件包含所选轮次的扫描结果和当时的原始快照字节。",
            ));
        }
        FileTask::OpenScanSession => {
            ui.label(theme::muted("从文件恢复离线快照和已完成的扫描结果。"));
        }
        FileTask::ImportLegacyPointers => {
            ui.label(theme::muted("请选择 .PTR 主文件。配套分片需单独选择。"));
        }
        FileTask::ImportLegacyScan => {
            ui.label(theme::muted("请选择原版 CE 保存的 ADDRESSES.* 地址列表。"));
        }
        FileTask::ImportStructure => {
            ui.label(theme::muted("选择包含结构布局的 .CSX 或 .CT 文件。"));
        }
        _ => {}
    }
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        if (ui
            .add_enabled(
                dialog.directory.parent().is_some(),
                egui::Button::new("↑ 上一级"),
            )
            .on_hover_text("Alt+↑")
            .clicked()
            || go_up)
            && let Some(directory) = dialog.directory.parent().map(Path::to_owned)
        {
            dialog.change_directory(directory);
        }
        if (quiet(ui, "刷新").on_hover_text("Ctrl+R").clicked() || refresh)
            && dialog.listing.is_none()
        {
            dialog.refresh();
        }
        if !dialog.task.filters().is_empty() {
            ui.checkbox(&mut dialog.show_all, "所有类型");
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
    let visible = dialog.visible_items();
    let mut selection = None;
    let mut clicked = None;
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0_f32, LINE))
        .corner_radius(2)
        .inner_margin(egui::Margin::same(5))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt(("file-list", &dialog.directory))
                .max_height((ui.ctx().content_rect().height() - 300.).clamp(75., 268.))
                .min_scrolled_height(75.)
                .auto_shrink([false, false])
                .show_rows(ui, 20.0, visible.len(), |ui, indices| {
                    for index in indices {
                        let item = visible[index];
                        let selected = dialog.selected.as_ref() == Some(&item.path);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 20.0),
                            Sense::click(),
                        );
                        if selected || response.hovered() {
                            ui.painter().rect_filled(rect, 1, SOFT);
                        }
                        let color = if item.directory { ACCENT } else { INK };
                        let prefix = if item.directory { "▶" } else { "·" };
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
                        // egui counts successive clicks globally. A quick click
                        // elsewhere followed by a file must not double-open it.
                        if response.clicked() {
                            clicked = Some(item.path.clone());
                        }
                        if response.double_clicked()
                            && dialog.last_clicked.as_ref() == Some(&item.path)
                        {
                            if item.directory {
                                new_directory = Some(item.path.clone());
                            } else if !dialog.task.save() {
                                open = Some(item.path.clone());
                            }
                        }
                        if response.clicked() && !item.directory {
                            selection = Some((item.label.clone(), item.path.clone()));
                        }
                    }
                    if dialog.listing.is_some() {
                        ui.label(theme::muted("正在读取目录…"));
                    } else if visible.is_empty() {
                        ui.label(theme::muted(if dialog.items.is_empty() {
                            "此文件夹为空"
                        } else {
                            "没有匹配的文件，可勾选所有类型。"
                        }));
                    }
                });
        });
    if clicked.is_some() {
        dialog.last_clicked = clicked;
    }
    if let Some((label, path)) = selection {
        dialog.selected = Some(path);
        dialog.path_input = label;
        dialog.error = None;
    }
    if let Some(directory) = new_directory {
        dialog.change_directory(directory);
    }
    if dialog.items.len() > directory::MAX_ITEMS {
        ui.label(
            RichText::new("文件夹内容较多，可直接输入完整路径。")
                .small()
                .color(AMBER),
        );
    }
    ui.horizontal(|ui| {
        ui.label("路径");
        let mut edit = TextEdit::singleline(&mut dialog.path_input)
            .char_limit(32768)
            .desired_width(f32::INFINITY)
            .hint_text("输入文件路径，按 Enter 确认")
            .show(ui);
        let response = edit.response;
        if std::mem::take(&mut dialog.focus_path) {
            response.request_focus();
            use egui::text::{CCursor, CCursorRange};
            edit.state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(dialog.path_input.chars().count()),
            )));
            edit.state.store(ui.ctx(), response.id);
        }
        if response.changed() {
            dialog.error = None;
            dialog.selected = None;
            dialog.last_clicked = None;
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
            let response = ui.add(
                TextEdit::singleline(&mut dialog.base_input)
                    .char_limit(32)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(165.0)
                    .hint_text("0"),
            );
            if response.changed() {
                dialog.error = None;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                match dialog.resolve_path() {
                    Ok(path) => open = Some(path),
                    Err(err) => dialog.error = Some(err.to_string()),
                }
            }
            ui.label(theme::muted("例如 10000000").small());
        });
    }
    if let Some(error) = &dialog.error {
        ui.label(RichText::new(error).small().color(ERROR));
    }
    let mut action = None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(dialog.can_submit(), egui::Button::new("系统文件窗口…"))
            .clicked()
        {
            action = Some(DialogAction::Native(dialog.task));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled_ui(dialog.can_submit(), |ui| {
                    primary(ui, dialog.task.confirm_label())
                })
                .inner
                .clicked()
            {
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
        } else if !dialog.can_submit() {
            dialog.error = Some("请先确认工作区包含的原始字节。".into());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_a_legacy_set_needs_a_source_and_companion_files_need_an_active_import() {
        let mut app = Studio::default();
        for task in [FileTask::ImportLegacyPointers, FileTask::ImportLegacyScan] {
            app.open_file_dialog(task);
            assert!(app.file_dialog.is_none());
            assert!(app.status.is_error && app.status.message.contains("离线快照"));
        }
        app.start_tutorial();
        app.open_file_dialog(FileTask::ImportLegacyValues);
        assert!(app.file_dialog.is_none());
        app.open_file_dialog(FileTask::ImportLegacyScan);
        assert_eq!(app.file_dialog.unwrap().task, FileTask::ImportLegacyScan);
    }

    #[test]
    fn saving_a_workspace_requires_explicit_consent_even_when_path_is_entered() {
        let mut dialog = FileDialog::new(
            FileTask::SaveScanWorkspace,
            PathBuf::from("."),
            "workspace.cework".into(),
            String::new(),
        );
        assert!(!dialog.can_submit());
        dialog.include_workspace_bytes = true;
        assert!(dialog.can_submit());
    }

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
}
