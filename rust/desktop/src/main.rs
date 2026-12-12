#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod documents;
mod scanner;
mod shell;
mod theme;
mod tutorial;
mod views;

use ce_core::{Editor, Error, Patch, Result, Search, Snapshot, Table};
pub(crate) use documents::FileTask;
use documents::{FileDialog, FileJob, LiveSession, NativeDialog};
use eframe::egui;
use scanner::Scanner;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tutorial::Tutorial;
use views::Views;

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
            .with_inner_size([1250.0, 790.0])
            .with_min_inner_size([920.0, 640.0])
            .with_icon(shell::app_icon()),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Cheat Engine · Rust 工作台",
        options,
        Box::new(|cc| {
            theme::install(&cc.egui_ctx);
            let mut studio = Studio::default();
            match launch {
                Launch::Welcome => {}
                Launch::Tutorial => studio.start_tutorial(),
                Launch::Snapshot { path, base } => {
                    studio.load_snapshot(path, base, false);
                }
                Launch::Live(path) => studio.connect_live(path),
            }
            Ok(Box::new(studio))
        }),
    )
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Launch {
    #[default]
    Welcome,
    Tutorial,
    Snapshot {
        path: PathBuf,
        base: u64,
    },
    Live(PathBuf),
}

impl Launch {
    fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Option<Self>> {
        let mut args = args.into_iter();
        let Some(command) = args.next() else {
            return Ok(Some(Self::Welcome));
        };
        let launch = match command.to_str() {
            Some("--tutorial") => Self::Tutorial,
            Some("--open") => {
                let path = args
                    .next()
                    .ok_or_else(|| invalid("请为 --open 指定路径。"))?;
                let base = match args.next() {
                    Some(option) if option == "--base" => ce_core::parse_address(
                        args.next()
                            .as_deref()
                            .and_then(std::ffi::OsStr::to_str)
                            .ok_or_else(|| invalid("请为 --base 指定十六进制地址。"))?,
                    )?,
                    Some(_) => return Err(invalid("打开快照支持可选的 --base 参数。")),
                    None => 0,
                };
                Self::Snapshot {
                    path: path.into(),
                    base,
                }
            }
            Some("--live") => Self::Live(
                args.next()
                    .ok_or_else(|| invalid("请为 --live 指定路径。"))?
                    .into(),
            ),
            Some("--help" | "-h") => {
                println!(
                    "ce-rs [--tutorial | --open <路径> [--base <十六进制地址>] | --live <路径>]"
                );
                return Ok(None);
            }
            _ => return Err(invalid("未知参数。使用 --help 查看启动选项。")),
        };
        if args.next().is_some() {
            return Err(invalid("多余的启动参数。"));
        }
        Ok(Some(launch))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Tab {
    #[default]
    Scan,
    Memory,
    Table,
    Pointers,
    Analysis,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Scan,
        Self::Memory,
        Self::Table,
        Self::Pointers,
        Self::Analysis,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Scan => "数值扫描",
            Self::Memory => "内存查看",
            Self::Table => "地址表",
            Self::Pointers => "指针搜索",
            Self::Analysis => "文件分析",
        }
    }
}

enum Confirmation {
    StartTutorial,
    ResetTutorial,
    ReplaceSnapshot {
        image: Snapshot,
        path: PathBuf,
        preserve_scan: bool,
    },
    ReplaceWithLive(Box<LiveSession>),
    ReplaceScanSession(Search, PathBuf),
    ReplaceTable(ce_core::TableImport, PathBuf),
    Overwrite(FileTask, PathBuf),
    Close,
    DisconnectLive,
}

struct Status {
    message: String,
    is_error: bool,
}

struct Studio {
    tab: Tab,
    editor: Option<Editor>,
    active_path: Option<PathBuf>,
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
    show_shortcuts: bool,
    allow_close: bool,
    status: Status,
    freeze_at: Instant,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            editor: None,
            active_path: None,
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
            show_shortcuts: false,
            allow_close: false,
            status: Status {
                message: "准备就绪".into(),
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
        self.can_apply_patches()
            && self.confirmation.is_none()
            && self.file_dialog.is_none()
            && self.native_dialog.is_none()
    }

    pub(crate) fn apply_patches(&mut self, patches: Vec<Patch>) -> Result<bool> {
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

    fn modal_open(&self) -> bool {
        self.file_dialog.is_some()
            || self.native_dialog.is_some()
            || self.confirmation.is_some()
            || self.show_warnings
            || self.show_shortcuts
            || self.has_structure_modal()
    }

    fn replace_target(&mut self, image: Snapshot, path: Option<PathBuf>, preserve_scan: bool) {
        if !preserve_scan {
            self.scanner.clear();
        }
        self.editor = Some(Editor::new(image));
        self.active_path = path;
        self.tutorial = None;
        self.live = None;
        self.jump_address = None;
        self.target_changed();
    }

    fn edit_history(&mut self, redo: bool) {
        if self.live.is_none()
            && self.file_job.is_none()
            && let Some(editor) = self.editor.as_mut()
        {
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
        self.poll_file_job();
        self.poll_native_dialog();
        self.poll_structure_job(ctx);
        self.poll_live(ctx);
        self.poll_scan(ctx);
        if self.can_refresh_table_freezes() && self.has_table_freezes() {
            let now = Instant::now();
            if now >= self.freeze_at {
                self.freeze_at = now + Duration::from_millis(350);
                self.refresh_table_freezes();
            }
            ctx.request_repaint_after(self.freeze_at.saturating_duration_since(now));
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            if self.file_job.is_some() || self.structure_job_running() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.notice("等待读写文件完成后再关闭。");
            } else if self.snapshot_dirty()
                || self.table_dirty
                || self.has_unsaved_structure()
                || self.live.as_ref().is_some_and(LiveSession::pending)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirmation = Some(Confirmation::Close);
            }
        }
        if !self.modal_open() && self.file_job.is_none() {
            self.shortcuts(ctx);
        }
        self.header(ctx);
        self.footer(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::PAPER)
                    .inner_margin(egui::Margin::symmetric(24, 16)),
            )
            .show(ctx, |ui| {
                ui.add_enabled_ui(self.file_job.is_none(), |ui| match self.tab {
                    Tab::Scan if self.editor.is_none() => self.welcome(ui),
                    Tab::Scan => self.scanner_view(ui),
                    Tab::Memory => self.memory_view(ui),
                    Tab::Table => self.table_view(ui),
                    Tab::Pointers => self.pointers_view(ui),
                    Tab::Analysis => self.analysis_view(ui),
                });
            });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_launch_selects_explicit_source() -> Result<()> {
        let args = ["--open", "中文路径.bin", "--base", "FF00"];
        assert_eq!(
            Launch::parse(args.into_iter().map(Into::into))?,
            Some(Launch::Snapshot {
                path: "中文路径.bin".into(),
                base: 0xFF00,
            })
        );
        assert!(Launch::parse(["--live"].into_iter().map(Into::into)).is_err());
        assert!(Launch::parse(["--tutorial", "extra"].into_iter().map(Into::into)).is_err());
        Ok(())
    }
}
