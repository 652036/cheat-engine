#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod debugger;
mod documents;
mod extensions;
mod imports;
mod scanner;
mod settings;
mod shell;
mod theme;
mod tutorial;
mod views;
#[path = "../assets/window_icon.rs"]
mod window_icon;

use ce_core::{Editor, Error, Patch, Result, Snapshot, Table};
pub(crate) use documents::FileTask;
use documents::{Confirmation, FileDialog, FileJob, Launch, LiveSession, NativeDialog};
use eframe::egui;
use scanner::Scanner;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tutorial::Tutorial;
use views::{TargetChange, Views};

fn main() -> eframe::Result {
    let launch = match Launch::parse(std::env::args_os().skip(1)) {
        Ok(Some(launch)) => launch,
        Ok(None) => return Ok(()),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size(shell::minimum_window_size())
            .with_icon(shell::app_icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        concat!("Cheat Engine · Rust ", env!("CARGO_PKG_VERSION")),
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mut studio = Studio::default();
            match settings::Store::open() {
                Ok((store, settings)) => {
                    studio.settings_store = store;
                    studio.settings = settings;
                }
                Err(error) => studio.error(format!("{error} 已保留原设置，本次使用默认配置。")),
            }
            launch.run(&mut studio);
            Ok(Box::new(studio))
        }),
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Tab {
    #[default]
    Scan,
    Memory,
    Table,
    Pointers,
    Analysis,
    Debug,
    Extensions,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Scan,
        Self::Memory,
        Self::Table,
        Self::Pointers,
        Self::Analysis,
        Self::Debug,
        Self::Extensions,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Scan => "数值扫描",
            Self::Memory => "内存查看",
            Self::Table => "地址表",
            Self::Pointers => "指针搜索",
            Self::Analysis => "文件分析",
            Self::Debug => "调试器",
            Self::Extensions => "脚本与扩展",
        }
    }
}

struct Status {
    message: String,
    is_error: bool,
}

struct Studio {
    tab: Tab,
    settings: settings::Settings,
    settings_store: settings::Store,
    shell: shell::Shell,
    debugger: debugger::Debugger,
    extensions: extensions::Extensions,
    imports: imports::Imports,
    origin_label: Option<String>,
    editor: Option<Editor>,
    active_path: Option<PathBuf>,
    workspace_path: Option<PathBuf>,
    table: Table,
    table_path: Option<PathBuf>,
    table_dirty: bool,
    jump_address: Option<u64>,
    views: Views,
    scanner: Scanner,
    tutorial: Option<Tutorial>,
    live: Option<LiveSession>,
    file_dialog: Option<FileDialog>,
    native_dialog: Option<NativeDialog>,
    file_job: Option<FileJob>,
    file_directory: PathBuf,
    confirmation: Option<Confirmation>,
    warnings: Vec<String>,
    show_warnings: bool,
    allow_close: bool,
    status: Status,
    freeze_at: Instant,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            settings: settings::Settings::default(),
            settings_store: settings::Store::default(),
            shell: shell::Shell::default(),
            debugger: debugger::Debugger::default(),
            extensions: extensions::Extensions::default(),
            imports: imports::Imports::default(),
            origin_label: None,
            editor: None,
            active_path: None,
            workspace_path: None,
            table: Table::default(),
            table_path: None,
            table_dirty: false,
            jump_address: None,
            views: Views::default(),
            scanner: Scanner::default(),
            tutorial: None,
            live: None,
            file_dialog: None,
            native_dialog: None,
            file_job: None,
            file_directory: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            confirmation: None,
            warnings: Vec::new(),
            show_warnings: false,
            allow_close: false,
            status: Status {
                message: "准备就绪    拖放快照或按 Ctrl+T 打开交互教程".into(),
                is_error: false,
            },
            freeze_at: Instant::now(),
        }
    }
}

impl Studio {
    pub(crate) fn notice(&mut self, message: impl ToString) {
        self.status = Status {
            message: theme::preview(&message.to_string(), 512).into_owned(),
            is_error: false,
        };
    }

    pub(crate) fn error(&mut self, message: impl ToString) {
        let message = message.to_string();
        self.status = Status {
            message: theme::preview(display_error(&message), 512).into_owned(),
            is_error: true,
        };
    }

    pub(crate) fn open_memory_at(&mut self, address: u64) {
        self.jump_address = Some(address);
        self.tab = Tab::Memory;
    }

    pub(crate) fn mark_table_dirty(&mut self) {
        self.table_dirty = true;
    }

    pub(crate) fn can_apply_patches(&self) -> bool {
        self.editor.is_some()
            && self.file_job.is_none()
            && self.live.as_ref().is_none_or(LiveSession::can_submit)
    }

    pub(crate) fn can_refresh_table_freezes(&self) -> bool {
        self.can_apply_patches() && !self.modal_open()
    }

    pub(crate) fn apply_patches(&mut self, patches: Vec<Patch>) -> Result<bool> {
        self.check_frozen_patches(&patches)?;
        self.commit_patches(patches)
    }

    // Internal commit point for preflighted manual writes, direct record
    // edits and corrections produced by the freeze planner.
    fn commit_patches(&mut self, patches: Vec<Patch>) -> Result<bool> {
        if !self.can_apply_patches() {
            return Err(invalid("当前数据源暂不可写。"));
        }
        if self.live.is_some() {
            return self.submit_live(&patches);
        }
        self.editor
            .as_mut()
            .ok_or_else(|| invalid("请先打开快照。"))?
            .apply(patches)
    }

    pub(crate) fn can_write_range(&self, address: u64, len: usize) -> bool {
        self.can_apply_patches()
            && len > 0
            && self
                .snapshot()
                .is_some_and(|image| image.read(address, len).is_ok())
            && self
                .live
                .as_ref()
                .is_none_or(|live| live.can_write_range(address, len))
    }

    fn snapshot(&self) -> Option<&Snapshot> {
        self.editor.as_ref().map(Editor::image)
    }

    fn snapshot_dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(Editor::is_dirty)
    }

    fn shell_modal_open(&self) -> bool {
        self.file_dialog.is_some()
            || self.native_dialog.is_some()
            || self.confirmation.is_some()
            || self.show_warnings
            || self.shell.modal_open()
    }

    fn modal_open(&self) -> bool {
        self.shell_modal_open()
            || self.imports_modal_open()
            || self.has_structure_modal()
            || self.has_pointer_modal()
            || self.has_scan_modal()
            || self.has_record_modal()
            || self.has_debugger_modal()
            || self.has_extension_modal()
    }

    fn replace_target(&mut self, image: Snapshot, path: Option<PathBuf>, preserve_scan: bool) {
        let change = self.classify_change(&image, path.is_some(), preserve_scan);
        if change == TargetChange::SameLayout {
            self.remember_scan_source();
        } else {
            self.workspace_path = None;
            // Conditions can be entered before opening the first data source.
            // Sessions, workspaces and tutorials install their own scan state.
            if self.snapshot().is_some() {
                self.scanner.clear();
            }
        }
        self.editor = Some(Editor::new(image));
        self.active_path = path;
        self.origin_label = None;
        self.tutorial = None;
        self.live = None;
        self.target_changed(change);
    }

    fn edit_history(&mut self, redo: bool) {
        if self.live.is_some() || self.file_job.is_some() {
            return;
        }
        let Some(patches) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.history_patches(redo))
        else {
            return;
        };
        if let Err(error) = self.check_frozen_patches(patches) {
            let action = if redo { "重做" } else { "撤销" };
            self.error(format!("无法{action}快照编辑 · {error}"));
            return;
        }
        if let Some(editor) = self.editor.as_mut() {
            let changed = if redo { editor.redo() } else { editor.undo() };
            if changed {
                self.notice(if redo {
                    "已重做快照编辑"
                } else {
                    "已撤销快照编辑"
                });
            }
        }
    }
}

impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Err(error) = self.settings_store.save(&self.settings) {
            eprintln!("无法保留设置 · {error}");
        }
    }
}

impl Studio {
    /// The same pass is exercised by the native shell and event-driven UI tests.
    fn frame(&mut self, ctx: &egui::Context) {
        views::custom::sync(ctx, &mut self.settings.numeric_presets);
        self.poll_file_job();
        self.poll_debugger(ctx);
        self.poll_extensions(ctx);
        self.poll_native_dialog();
        self.poll_structure_job(ctx);
        self.poll_live(ctx);
        self.poll_scan(ctx);
        if self.can_refresh_table_freezes() && self.has_table_freezes() {
            let now = Instant::now();
            if now >= self.freeze_at {
                self.freeze_at = now + Duration::from_millis(self.settings.freeze_ms);
                self.refresh_table_freezes();
            }
            ctx.request_repaint_after(self.freeze_at.saturating_duration_since(now));
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.request_close(ctx);
        }
        if !self.modal_open() && self.file_job.is_none() {
            self.accept_drop(ctx);
            if !self.modal_open() && self.file_job.is_none() && !egui::Popup::is_any_open(ctx) {
                self.shortcuts(ctx);
            }
        }
        self.workspace_ui(ctx);
        self.dialogs(ctx);
        if self.file_job.is_some() || self.native_dialog.is_some() {
            ctx.request_repaint_after(Duration::from_millis(35));
        }
    }
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Invalid(reason.into())
}

fn display_error(message: &str) -> &str {
    message
        .strip_prefix("invalid input: ")
        .or_else(|| message.strip_prefix("invalid data: "))
        .unwrap_or(message)
}
