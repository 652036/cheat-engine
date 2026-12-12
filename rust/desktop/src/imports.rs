//! Selecting files only opens a draft. The worker validates all inputs before
//! the user can install a result in the offline scanner or pointer page.
#[cfg(test)]
mod tests;
mod ui;

use crate::{FileTask, Studio, egui, invalid};
use ce_core::{
    Progress, Result, Snapshot,
    imports::{
        LegacyFile, MAX_PARTS, ModuleBase, PointerHeader, PointerImport, PointerSettings,
        SavedScanFormat, ScanImport, ScanSettings, import_pointers, import_scan,
    },
    parse_address,
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Imports {
    current: Option<Session>,
}

struct Session {
    image: Snapshot,
    first: LegacyFile,
    parts: Vec<LegacyFile>,
    draft: Draft,
    width: Option<usize>,
    job: Option<Job>,
    ready: Option<Verified>,
    error: Option<String>,
}

enum Draft {
    Pointers {
        header: PointerHeader,
        target: String,
        allow_saved: bool,
        overrides: Vec<String>,
    },
    Scan {
        format: SavedScanFormat,
        kind: String,
        alignment: String,
    },
}

enum Plan {
    Pointers(PointerSettings),
    Scan(ScanSettings),
}

enum Verified {
    Pointers(PointerImport),
    Scan(ScanImport),
}

enum Action {
    None,
    Browse,
    Check,
    Apply,
    Edit,
    Cancel,
}

struct Job {
    progress: Progress,
    receiver: Receiver<Result<Verified>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

impl Session {
    fn open(image: Snapshot, task: FileTask, first: LegacyFile) -> Result<Self> {
        let draft = match task {
            FileTask::ImportLegacyPointers => {
                let header = PointerHeader::load(&first)?;
                Draft::Pointers {
                    overrides: vec![String::new(); header.modules.len()],
                    header,
                    target: String::new(),
                    allow_saved: false,
                }
            }
            FileTask::ImportLegacyScan => Draft::Scan {
                format: SavedScanFormat::inspect(&first)?,
                kind: String::new(),
                alignment: String::new(),
            },
            _ => return Err(invalid("请先选择原版结果主文件。")),
        };
        Ok(Self {
            image,
            first,
            parts: Vec::new(),
            draft,
            width: None,
            job: None,
            ready: None,
            error: None,
        })
    }

    fn add_part(&mut self, file: LegacyFile) -> Result<()> {
        if self.ready.is_some() || self.job.is_some() {
            return Err(invalid("请先返回导入选项。"));
        }
        if file.path() == self.first.path() || file.path().parent() != self.first.path().parent() {
            return Err(invalid("请选择同一目录内不同的配套文件。"));
        }
        if matches!(self.draft, Draft::Scan { .. }) {
            self.parts.clear();
        }
        if self.parts.len() >= MAX_PARTS
            || self
                .parts
                .iter()
                .any(|previous| previous.path() == file.path())
        {
            return Err(invalid(format!("最多选择 {MAX_PARTS} 个不同的分片。")));
        }
        self.parts.push(file);
        self.error = None;
        Ok(())
    }

    fn plan(&self) -> Result<Plan> {
        if self.parts.is_empty() {
            return Err(invalid("请先选择配套数据文件。"));
        }
        let width = self
            .width
            .ok_or_else(|| invalid("请选择 4 或 8 字节宽度。"))?;
        match &self.draft {
            Draft::Pointers {
                target,
                allow_saved,
                overrides,
                ..
            } => {
                let module_bases = overrides
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| !value.trim().is_empty())
                    .map(|(index, value)| {
                        Ok(ModuleBase {
                            index,
                            base: parse_address(value)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Plan::Pointers(PointerSettings {
                    target: parse_address(target)?,
                    pointer_width: width,
                    use_saved_bases: *allow_saved,
                    module_bases,
                }))
            }
            Draft::Scan {
                kind,
                format,
                alignment,
            } => {
                let region_alignment = if *format == SavedScanFormat::Region {
                    Some(
                        alignment
                            .trim()
                            .parse()
                            .map_err(|_| invalid("请输入十进制对齐字节数。"))?,
                    )
                } else {
                    None
                };
                Ok(Plan::Scan(ScanSettings {
                    kind: kind.parse()?,
                    address_width: width,
                    region_alignment,
                }))
            }
        }
    }

    fn start(&mut self) -> Result<()> {
        let plan = self.plan()?;
        let (sender, receiver) = mpsc::channel();
        let progress = Progress::default();
        let worker = progress.clone();
        let first = self.first.clone();
        let parts = self.parts.clone();
        let image = self.image.clone();
        thread::Builder::new()
            .name("legacy-import".into())
            .spawn(move || {
                let result = match plan {
                    Plan::Pointers(options) => {
                        import_pointers(&image, &first, &parts, &options, &worker)
                            .map(Verified::Pointers)
                    }
                    Plan::Scan(options) => {
                        import_scan(&image, &first, &parts[0], options, &worker).map(Verified::Scan)
                    }
                };
                let _ = sender.send(result);
            })?;
        self.job = Some(Job { progress, receiver });
        Ok(())
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        match job.receiver.try_recv() {
            Ok(Ok(ready)) => self.ready = Some(ready),
            Ok(Err(error)) => self.error = Some(error.to_string()),
            Err(TryRecvError::Disconnected) => self.error = Some("导入核验线程已中止。".to_owned()),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
        }
        self.job = None;
    }

    fn finish(self, studio: &mut Studio) -> Result<()> {
        let mut sources = Vec::with_capacity(1 + self.parts.len());
        for input in std::iter::once(&self.first).chain(&self.parts) {
            input.verify()?;
            sources.push(input.path().to_owned());
        }
        match self.ready.ok_or_else(|| invalid("请先核验结果。"))? {
            Verified::Pointers(result) => studio.install_imported_pointers(result.set, sources),
            Verified::Scan(result) => studio.install_imported_scan(result.search, sources),
        }
    }
}

impl Studio {
    fn import_image(&self) -> Result<&Snapshot> {
        if self.live.is_some()
            || self.file_job.is_some()
            || self.scanner.running()
            || self.structure_job_running()
        {
            return Err(invalid("请结束当前任务并打开对应的离线快照。"));
        }
        self.snapshot()
            .ok_or_else(|| invalid("请先打开与原版 CE 结果对应的离线快照。"))
    }

    fn select_legacy_file(&mut self, task: FileTask, path: PathBuf) -> Result<()> {
        let image = self.import_image()?.clone();
        if task == FileTask::ImportLegacyValues {
            let current = self
                .imports
                .current
                .as_mut()
                .ok_or_else(|| invalid("请先选择原版结果主文件。"))?;
            current.add_part(LegacyFile::select(path)?)
        } else {
            if self.imports.current.is_some() {
                return Err(invalid("请先关闭当前导入。"));
            }
            self.imports.current = Some(Session::open(image, task, LegacyFile::select(path)?)?);
            Ok(())
        }
    }

    pub(crate) fn import_legacy_file(&mut self, task: FileTask, path: PathBuf) {
        if let Err(error) = self.select_legacy_file(task, path) {
            if let Some(session) = &mut self.imports.current {
                session.error = Some(error.to_string());
            } else {
                self.error(error);
            }
        }
    }

    pub(crate) fn imports_modal_open(&self) -> bool {
        self.imports.current.is_some()
    }

    pub(crate) fn imports_ui(&mut self, ctx: &egui::Context) {
        let Some(mut session) = self.imports.current.take() else {
            return;
        };
        if !self.import_image().is_ok_and(|image| {
            image.same_layout(&session.image) && std::ptr::eq(image.bytes(), session.image.bytes())
        }) {
            self.error("快照或任务状态已变更，本次导入已取消。");
            return;
        }
        session.poll(ctx);
        match session.show(ctx) {
            Action::None => {}
            Action::Cancel => return,
            Action::Edit => {
                session.error = None;
                session.ready = None;
            }
            Action::Browse => {
                self.imports.current = Some(session);
                self.open_file_dialog(FileTask::ImportLegacyValues);
                return;
            }
            Action::Check => {
                session.error = session.start().err().map(|error| error.to_string());
                ctx.request_repaint();
            }
            Action::Apply => {
                if let Err(error) = session.finish(self) {
                    self.error(error);
                }
                return;
            }
        }
        self.imports.current = Some(session);
    }
}
