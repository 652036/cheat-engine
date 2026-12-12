//! Renderers expose commands. Selection, availability and document transitions
//! are resolved here so the menu, toolbar, and shortcuts cannot disagree.
use super::PopupPage;
use crate::{
    Confirmation, FileTask, Studio, Tab, egui,
    settings::{MAX_ZOOM, MIN_ZOOM},
};
use FileTask::*;
use egui::{Context, Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    File(FileTask),
    Recent(usize),
    ClearRecent,
    NewImage,
    CloseTarget,
    Disconnect,
    NewTable,
    NewRecord,
    Unfreeze,
    Undo,
    Redo,
    StartScan,
    ResetScan,
    NewScanTab,
    CloseScanTab,
    Panel(Tab),
    ToggleDock,
    Toolbar,
    ResetLayout,
    Fullscreen,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    Settings,
    Tutorial,
    Shortcuts,
    About,
    Quit,
}

impl Command {
    pub(super) fn label(self) -> &'static str {
        use Command::*;
        match self {
            File(task) => task.title(),
            Recent(_) => "最近打开",
            ClearRecent => "清空最近文件",
            NewImage => "新建快照…",
            CloseTarget => "关闭数据源",
            Disconnect => "断开协作连接",
            NewTable => "新建地址表",
            NewRecord => "手动添加地址…",
            Unfreeze => "全部解冻",
            Undo => "撤销快照修改",
            Redo => "重做快照修改",
            StartScan => "执行扫描",
            ResetScan => "重置扫描",
            NewScanTab => "新建扫描页",
            CloseScanTab => "关闭扫描页",
            Panel(tab) => tab.label(),
            ToggleDock => "扫描页地址表",
            Toolbar => "快捷工具栏",
            ResetLayout => "恢复布局",
            Fullscreen => "全屏",
            ZoomIn => "放大",
            ZoomOut => "缩小",
            ResetZoom => "恢复默认比例",
            Settings => "选项…",
            Tutorial => "交互教程",
            Shortcuts => "快捷键",
            About => "关于 Cheat Engine Rust",
            Quit => "退出",
        }
    }

    pub(super) fn shortcut(self, tab: Tab) -> &'static str {
        use Command::*;
        match self {
            File(OpenSnapshot) => "Ctrl+O",
            File(SaveSnapshot) if !matches!(tab, Tab::Extensions | Tab::Table) => "Ctrl+S",
            File(SaveScript) if tab == Tab::Extensions => "Ctrl+S",
            File(ImportTable) => "Ctrl+Shift+O",
            File(ExportTable) if tab == Tab::Table => "Ctrl+S",
            File(ExportTable) => "Ctrl+Shift+S",
            File(ConnectLive) => "Ctrl+L",
            Undo => "Ctrl+Z",
            Redo => "Ctrl+Y",
            StartScan if tab == Tab::Scan => "F5",
            NewScanTab if tab == Tab::Scan => "Ctrl+N",
            CloseScanTab if tab == Tab::Scan => "Ctrl+W",
            Panel(tab) => tab.shortcut(),
            ToggleDock => "F6",
            Settings => "Ctrl+,",
            Fullscreen => "F11",
            ZoomIn => "Ctrl++",
            ZoomOut => "Ctrl+-",
            ResetZoom => "Ctrl+0",
            Tutorial => "Ctrl+T",
            Shortcuts => "F1",
            _ => "",
        }
    }

    pub(super) fn enabled(self, app: &Studio) -> bool {
        use Command::*;
        if app.modal_open() || app.file_job.is_some() || app.structure_job_running() {
            return false;
        }
        let has_target = app.snapshot().is_some();
        let scan = app.scanner.result().is_some();
        match self {
            File(SaveSnapshot | CompareSnapshot) | CloseTarget => has_target,
            File(OpenNext | SaveScanSession | ExportScanResults | OpenScanReference) => {
                scan && !app.scanner.running()
            }
            File(SaveScanWorkspace) => has_target && !app.scanner.running(),
            File(SaveScanReference) => {
                app.scanner.reference_image().is_some() && !app.scanner.running()
            }
            File(ExportTable) => app.can_export_table(),
            Recent(index) => app.settings.recent.get(index).is_some(),
            ClearRecent => !app.settings.recent.is_empty(),
            ZoomOut => app.settings.zoom_percent > MIN_ZOOM,
            ZoomIn => app.settings.zoom_percent < MAX_ZOOM,
            ResetZoom => app.settings.zoom_percent != 100,
            Disconnect => app.live.is_some(),
            Unfreeze => app.has_table_freezes(),
            Undo => {
                app.live.is_none() && app.editor.as_ref().is_some_and(ce_core::Editor::can_undo)
            }
            Redo => {
                app.live.is_none() && app.editor.as_ref().is_some_and(ce_core::Editor::can_redo)
            }
            StartScan => has_target && !app.scanner.running(),
            ResetScan => scan && !app.scanner.running(),
            NewScanTab | CloseScanTab => !app.scanner.running(),
            _ => true,
        }
    }

    pub(super) fn selected(self, app: &Studio, ctx: &Context) -> bool {
        use Command::*;
        match self {
            Panel(tab) => app.tab == tab,
            ToggleDock => app.settings.show_dock,
            Toolbar => app.settings.show_toolbar,
            Fullscreen => ctx.input(|i| i.viewport().fullscreen.unwrap_or_default()),
            _ => false,
        }
    }

    pub(super) fn perform(self, app: &mut Studio, ctx: &Context) {
        use Command::*;
        if !self.enabled(app) {
            return;
        }
        match self {
            File(task) => app.open_file_dialog(task),
            Recent(index) => {
                let entry = app.settings.recent[index].clone();
                app.execute_file_task(entry.task(), entry.path, entry.base);
            }
            ClearRecent => {
                app.settings.recent.clear();
                app.save_preferences("最近文件列表已清空。");
            }
            NewImage => app.shell.new_image = Some(super::NewImage::default()),
            CloseTarget => app.request_change(Confirmation::CloseTarget),
            Disconnect => app.request_change(Confirmation::DisconnectLive),
            NewTable => app.request_change(Confirmation::NewTable),
            NewRecord => app.new_record(),
            Unfreeze => {
                app.release_all_freezes();
                app.notice("已停止冻结所有地址。");
            }
            Undo => app.edit_history(false),
            Redo => app.edit_history(true),
            StartScan => {
                app.tab = Tab::Scan;
                app.start_scan();
            }
            ResetScan => {
                app.tab = Tab::Scan;
                app.reset_scan_tab();
            }
            NewScanTab => {
                app.tab = Tab::Scan;
                app.new_scan_tab();
            }
            CloseScanTab => {
                app.tab = Tab::Scan;
                app.close_scan_tab();
            }
            Panel(tab) => app.tab = tab,
            ToggleDock => {
                app.tab = Tab::Scan;
                app.settings.show_dock = !app.settings.show_dock;
            }
            Toolbar => app.settings.show_toolbar = !app.settings.show_toolbar,
            ResetLayout => {
                app.settings.reset_layout();
                app.notice("已恢复默认工作区布局。");
            }
            ZoomIn => app.settings.zoom_percent = (app.settings.zoom_percent + 10).min(MAX_ZOOM),
            ZoomOut => app.settings.zoom_percent = (app.settings.zoom_percent - 10).max(MIN_ZOOM),
            ResetZoom => app.settings.zoom_percent = 100,
            Fullscreen => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!self.selected(app, ctx)))
            }
            Settings => app.shell.preferences = Some(app.settings.clone()),
            Tutorial => app.request_tutorial(),
            Shortcuts => app.shell.help = Some(PopupPage::Shortcuts),
            About => app.shell.help = Some(PopupPage::About),
            Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }
}

impl Tab {
    const KEYS: [Key; 7] = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
    ];
    pub(super) const fn shortcut(self) -> &'static str {
        match self {
            Self::Scan => "Ctrl+1",
            Self::Memory => "Ctrl+2",
            Self::Table => "Ctrl+3",
            Self::Pointers => "Ctrl+4",
            Self::Analysis => "Ctrl+5",
            Self::Debug => "Ctrl+6",
            Self::Extensions => "Ctrl+7",
        }
    }
}

fn shortcut(modifiers: Modifiers, key: Key, tab: Tab, editing: bool) -> Option<Command> {
    use Command::*;
    // consume_key ignores extra Alt/Shift modifiers. An exact comparison
    // keeps Ctrl+Alt+letter available to opt-in address-table hotkeys.
    if modifiers.matches_exact(Modifiers::COMMAND) {
        if let Some(index) = Tab::KEYS.iter().position(|&k| k == key) {
            return Some(Panel(Tab::ALL[index]));
        }
        return match key {
            Key::O => Some(File(OpenSnapshot)),
            Key::S => Some(File(match tab {
                Tab::Extensions => SaveScript,
                Tab::Table => ExportTable,
                _ => SaveSnapshot,
            })),
            Key::L => Some(File(ConnectLive)),
            Key::T => Some(Tutorial),
            Key::Comma => Some(Settings),
            Key::Plus | Key::Equals => Some(ZoomIn),
            Key::Minus => Some(ZoomOut),
            Key::Num0 => Some(ResetZoom),
            Key::Z if !editing => Some(Undo),
            Key::Y if !editing => Some(Redo),
            _ => None,
        };
    }
    if modifiers.matches_exact(Modifiers::COMMAND | Modifiers::SHIFT) {
        return match key {
            Key::O => Some(File(ImportTable)),
            Key::Plus | Key::Equals => Some(ZoomIn),
            Key::S => Some(File(ExportTable)),
            Key::Z if !editing => Some(Redo),
            _ => None,
        };
    }
    if modifiers.is_none() {
        return match key {
            Key::F1 => Some(Shortcuts),
            Key::F6 => Some(ToggleDock),
            Key::F11 => Some(Fullscreen),
            _ => None,
        };
    }
    None
}

impl Studio {
    pub(crate) fn shortcuts(&mut self, ctx: &Context) {
        let editing = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        let mut command = None;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat: false,
                    ..
                } = event
                    && command.is_none()
                    && let Some(action) = shortcut(*modifiers, *key, self.tab, editing)
                {
                    command = Some(action);
                    return false;
                }
                true
            });
        });
        if let Some(action) = command {
            action.perform(self, ctx);
            return;
        }
        if !editing {
            self.record_shortcuts(ctx);
        }
        if !self.modal_open() {
            self.scan_shortcuts(ctx);
        }
    }

    pub(crate) fn accept_drop(&mut self, ctx: &Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        match files.as_slice() {
            [] => {}
            [file] if file.path.as_ref().is_some_and(|p| p.is_file()) => {
                let path = file.path.as_ref().expect("path checked");
                let task = FileTask::for_path(path);
                if task == FileTask::OpenSnapshot {
                    self.open_snapshot_picker_at(path);
                } else {
                    self.execute_file_task(task, path.clone(), 0);
                }
            }
            [_] => self.error("请选择本地文件。"),
            _ => self.error("请一次拖入一个文件。"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_have_exact_modifiers_and_route_save_to_current_editor() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        assert_eq!(shortcut(ctrl, Key::Z, Tab::Memory, true), None);
        assert_eq!(
            shortcut(ctrl, Key::Z, Tab::Memory, false),
            Some(Command::Undo)
        );
        assert_eq!(
            shortcut(ctrl | Modifiers::ALT, Key::O, Tab::Scan, false),
            None
        );
        assert_eq!(
            shortcut(ctrl | Modifiers::SHIFT, Key::O, Tab::Scan, false),
            Some(Command::File(ImportTable))
        );
        for (panel, task) in [
            (Tab::Memory, SaveSnapshot),
            (Tab::Table, ExportTable),
            (Tab::Extensions, SaveScript),
        ] {
            assert_eq!(
                shortcut(ctrl, Key::S, panel, true),
                Some(Command::File(task))
            );
        }
        for (index, key) in Tab::KEYS.iter().enumerate() {
            assert_eq!(
                shortcut(ctrl, *key, Tab::Scan, true),
                Some(Command::Panel(Tab::ALL[index]))
            );
        }
    }
}
