//! The interpreter has no handle to the application. A worker receives an
//! immutable offline image, table and script. Only the UI can accept a batch.

mod editor;
mod library;
mod panel;
#[cfg(test)]
mod tests;

use crate::{FileTask, Studio, Tab, egui, invalid};
use ce_core::{
    Error, ModuleMap, Result, Table,
    extensions::{
        Access, InstalledPlugin, Manifest, Preview, ScriptContext, ScriptControl, load_script,
        run_script, save_script,
    },
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

const OVERVIEW: &str = include_str!("../../examples/extensions/overview.lua");
const TUTORIAL: &str = include_str!("../../examples/extensions/tutorial.lua");
const PATTERN: &str = include_str!("../../examples/extensions/pattern.lua");
const RECORDS: &str = include_str!("../../examples/extensions/records.lua");
const CODEPAGES: &str = include_str!("../../examples/extensions/codepages.lua");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Editor,
    Library,
}

struct Draft {
    source: String,
    path: Option<PathBuf>,
    preview: bool,
}

enum Prompt {
    Discard(Draft),
    Install {
        previous: Option<InstalledPlugin>,
        manifest: Manifest,
    },
    Enable {
        item: InstalledPlugin,
        allow_preview: bool,
    },
    Remove(InstalledPlugin),
    Apply,
    Reference,
}

#[derive(Clone, PartialEq, Eq)]
enum Execution {
    Editor { source: String, access: Access },
    Plugin(Manifest),
}

impl Execution {
    fn script(&self) -> (&str, Access) {
        match self {
            Self::Editor { source, access } => (source, *access),
            Self::Plugin(item) => (&item.source, item.access),
        }
    }
}

struct Reviewed {
    report: Preview,
    records: Arc<Table>,
    modules: ModuleMap,
    pointer_width: usize,
    execution: Execution,
}

struct Worker {
    control: ScriptControl,
    receiver: Receiver<Result<Reviewed>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

pub(crate) struct Extensions {
    draft: Draft,
    clean: String,
    page: Page,
    library: library::Library,
    prompt: Option<Prompt>,
    changes_tab: bool,
    review: Option<Reviewed>,
    worker: Option<Worker>,
    error: Option<String>,
    document_id: u64,
}

impl Default for Extensions {
    fn default() -> Self {
        Self {
            draft: Draft {
                source: OVERVIEW.to_owned(),
                path: None,
                preview: false,
            },
            clean: OVERVIEW.to_owned(),
            page: Page::Editor,
            library: library::Library::default(),
            prompt: None,
            changes_tab: false,
            review: None,
            worker: None,
            error: None,
            document_id: 0,
        }
    }
}

impl Extensions {
    fn invalidate(&mut self) {
        self.worker = None;
        self.review = None;
        self.error = None;
        if matches!(self.prompt, Some(Prompt::Apply)) {
            self.prompt = None;
        }
    }
    fn selected_plugin(&self) -> Option<&InstalledPlugin> {
        (self.page == Page::Library)
            .then(|| self.library.selected())
            .flatten()
    }

    fn execution(&self) -> Result<Execution> {
        match self.page {
            Page::Editor => {
                if self.draft.source.trim().is_empty() {
                    return Err(invalid("请先输入 Lua 脚本"));
                }
                let access = if self.draft.preview {
                    Access::Preview
                } else {
                    Access::Inspect
                };
                Ok(Execution::Editor {
                    source: self.draft.source.clone(),
                    access,
                })
            }
            Page::Library => {
                let item = self
                    .selected_plugin()
                    .ok_or_else(|| invalid("请选择插件"))?;
                self.library.storage()?.check_enabled(&item.manifest)?;
                Ok(Execution::Plugin(item.manifest.clone()))
            }
        }
    }
}

impl Studio {
    pub(crate) fn has_extension_modal(&self) -> bool {
        self.extensions.prompt.is_some()
    }
    pub(crate) fn has_unsaved_extensions(&self) -> bool {
        self.extensions.draft.source != self.extensions.clean
    }

    pub(crate) fn extensions_target_changed(&mut self) {
        self.extensions.invalidate();
    }

    fn script_problem(&mut self, error: impl ToString) {
        let message = error.to_string();
        self.error(&message);
        self.extensions.error = Some(message);
    }

    fn open_draft(&mut self, draft: Draft) {
        if self.has_unsaved_extensions() {
            self.extensions.prompt = Some(Prompt::Discard(draft));
        } else {
            self.replace_draft(draft);
        }
    }

    fn replace_draft(&mut self, draft: Draft) {
        if let Some(path) = &draft.path {
            self.remember_file(FileTask::OpenScript, path, 0);
        }
        let ext = &mut self.extensions;
        ext.invalidate();
        ext.page = Page::Editor;
        ext.document_id = ext.document_id.wrapping_add(1);
        ext.clean.clone_from(&draft.source);
        ext.draft = draft;
        self.notice("已载入脚本文本，尚未执行");
    }

    pub(crate) fn script_source_path(&self) -> Option<&std::path::Path> {
        self.extensions.draft.path.as_deref()
    }

    /// Both pages export Lua. Only the editor saves the draft that owns this path.
    pub(crate) fn saving_editor_script(&self) -> bool {
        self.extensions.page == Page::Editor
    }

    pub(crate) fn extension_file(&mut self, task: FileTask, path: PathBuf, overwrite: bool) {
        self.tab = Tab::Extensions;
        if matches!(task, FileTask::OpenScript | FileTask::ImportPlugin) {
            self.extensions.invalidate();
        }
        let result = match task {
            FileTask::OpenScript => load_script(&path).map(|source| {
                self.open_draft(Draft {
                    source,
                    path: Some(path),
                    preview: false,
                });
            }),
            FileTask::SaveScript => self.save_lua(path, overwrite),
            FileTask::ImportPlugin => {
                Manifest::load(&path).and_then(|manifest| self.review_install(manifest))
            }
            _ => Err(invalid("此文件操作不适用于脚本或插件")),
        };
        if let Err(error) = result {
            self.script_problem(error);
        }
    }

    fn save_lua(&mut self, path: PathBuf, overwrite: bool) -> Result<()> {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
        {
            return Err(invalid("脚本请另存为 .lua 文件"));
        }
        self.check_save_destination(FileTask::SaveScript, &path, overwrite)?;
        let ext = &self.extensions;
        let source = if ext.page == Page::Library {
            &ext.selected_plugin()
                .ok_or_else(|| invalid("请先选择一个插件"))?
                .manifest
                .source
        } else {
            &ext.draft.source
        };
        match save_script(&path, source, overwrite) {
            Err(Error::Io(err))
                if !overwrite && err.kind() == std::io::ErrorKind::AlreadyExists =>
            {
                self.confirm_overwrite(FileTask::SaveScript, path);
                return Ok(());
            }
            result => result?,
        }
        if self.extensions.page == Page::Editor {
            self.extensions
                .clean
                .clone_from(&self.extensions.draft.source);
            self.extensions.draft.path = Some(path.clone());
        }
        self.remember_file(FileTask::SaveScript, &path, 0);
        self.notice(format!("已保存脚本文本 {}", path.display()));
        Ok(())
    }

    fn start_script(&mut self) -> Result<()> {
        if self.live.is_some() {
            return Err(invalid(
                "脚本仅适用于离线快照，请先将数据另存为快照并单独打开",
            ));
        }
        if self.extensions.worker.is_some() || self.file_job.is_some() {
            return Err(invalid("请等待当前任务完成"));
        }
        let image = self
            .snapshot()
            .cloned()
            .ok_or_else(|| invalid("请先打开离线快照或教程"))?;
        self.extensions.invalidate();
        let execution = self.extensions.execution()?;
        let (pointer_width, modules) = self.script_table_settings();
        let records = Arc::new(self.table.clone());
        let context = ScriptContext {
            image,
            table: records.clone(),
            pointer_width,
            modules: modules.clone(),
        };
        let control = ScriptControl::default();
        let worker_control = control.clone();
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("snapshot-lua".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let (source, access) = execution.script();
                let result =
                    run_script(context, source, access, &worker_control).map(|report| Reviewed {
                        report,
                        records,
                        modules,
                        pointer_width,
                        execution,
                    });
                let _ = sender.send(result);
            })?;
        self.extensions.worker = Some(Worker { control, receiver });
        self.notice("正在离线预览脚本");
        Ok(())
    }

    pub(crate) fn poll_extensions(&mut self, ctx: &egui::Context) {
        let Some(worker) = &self.extensions.worker else {
            return;
        };
        let result = match worker.receiver.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Disconnected) => Err(invalid("脚本工作线程已退出")),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(20));
                return;
            }
        };
        let cancelled = worker.control.is_cancelled();
        self.extensions.worker = None;
        match result {
            _ if cancelled => self.notice("已取消本次预览"),
            Err(Error::Cancelled) => self.notice("已取消本次预览"),
            Err(error) => self.script_problem(error),
            Ok(review) => {
                if self.live.is_some()
                    || !self
                        .snapshot()
                        .is_some_and(|image| review.report.still_current(image))
                {
                    self.script_problem("运行期间快照已变更，结果已丢弃");
                    return;
                }
                let count = review.report.changes().len();
                let output = review.report.rows().len();
                self.extensions.changes_tab = count > 0;
                self.extensions.review = Some(review);
                self.notice(if count == 0 {
                    format!("运行完成，共 {output} 条输出，无修改建议")
                } else {
                    format!("预览结束，共 {count} 项修改建议，尚未应用")
                });
            }
        }
    }

    fn apply_script(&mut self) -> Result<()> {
        if self.live.is_some() || !self.can_apply_patches() || self.has_table_freezes() {
            return Err(invalid(
                "请使用可编辑的离线快照，先解除冻结并等待文件任务完成",
            ));
        }
        let review = self
            .extensions
            .review
            .take()
            .ok_or_else(|| invalid("请重新预览"))?;
        // Re-read enabled state and compare the exact source and privileges,
        // even if a future caller forgets to invalidate the panel on a change.
        if self.extensions.execution()? != review.execution {
            return Err(invalid("脚本、插件选择或权限已变更，请重新预览"));
        }
        let (width, modules) = self.script_table_settings();
        if width != review.pointer_width
            || modules != review.modules
            || self.table != *review.records
        {
            return Err(invalid("地址表或解析设置已改变，请重新预览"));
        }
        let image = self.snapshot().ok_or_else(|| invalid("请先打开离线快照"))?;
        let patches = review.report.into_changes(image)?;
        let count = patches.len();
        if count == 0 {
            return Err(invalid("没有待应用的修改"));
        }
        self.apply_patches(patches)?;
        self.notice(format!("已应用 {count} 项离线修改，可一次撤销"));
        Ok(())
    }
}
