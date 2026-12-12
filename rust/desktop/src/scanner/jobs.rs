//! One cancellable background task owns the active page; changing targets
//! drops the receiver, so late replies can never repopulate a different tab.
use super::*;

enum Completion {
    Round(Search, Option<Mode>, bool),
    Reference(PathBuf, Snapshot),
}

pub(super) struct Job {
    receiver: Receiver<Result<Completion>>,
    pub(super) progress: Progress,
    started: Instant,
}

impl Scanner {
    fn launch(
        &mut self,
        run: impl FnOnce(&Progress) -> Result<Completion> + Send + 'static,
    ) -> Result<()> {
        if self.running() {
            return Err(invalid("请等待当前任务完成。"));
        }
        let (sender, receiver) = channel();
        let progress = Progress::default();
        let token = progress.clone();
        thread::Builder::new()
            .name("snapshot-scan".to_owned())
            .spawn(move || {
                let _ = sender.send(run(&token));
            })?;
        self.job = Some(Job {
            receiver,
            progress,
            started: Instant::now(),
        });
        Ok(())
    }
    fn begin(&mut self, image: Snapshot) -> Result<()> {
        let current = self.result().cloned();
        let draft = self.page().draft.portable();
        let reference = self.reference_image().cloned();
        let query = &draft.query;
        let show_hex = if current.is_none() {
            query.hex && (query.kind.is_int() || query.all_numeric)
        } else {
            self.page().show_hex
        };
        self.launch(move |progress| {
            let result = draft.run(&image, current.as_ref(), reference.as_ref(), progress)?;
            Ok(Completion::Round(result, Some(draft.query.mode), show_hex))
        })
    }

    pub(super) fn filter(&mut self, keep: bool) -> Result<()> {
        let result = self
            .result()
            .cloned()
            .ok_or_else(|| invalid("请先扫描。"))?;
        let rows = self.page().selection.clone();
        if rows.is_empty() {
            return Err(invalid("请先选择结果。"));
        }
        let show_hex = self.page().show_hex;
        self.page_mut().auto = None;
        self.launch(move |progress| {
            result
                .filter_rows(&rows, keep, progress)
                .map(|filtered| Completion::Round(filtered, None, show_hex))
        })
    }

    fn finish(&mut self, ctx: &egui::Context) -> Option<Result<(Completion, Duration)>> {
        let job = self.job.as_ref()?;
        let reply = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(35));
                return None;
            }
            Err(TryRecvError::Disconnected) => Err(invalid("扫描线程提前结束。")),
        };
        let duration = job.started.elapsed();
        let cancelled = job.progress.is_cancelled();
        self.job = None;
        Some(if cancelled {
            Err(Error::Cancelled)
        } else {
            reply.map(|output| (output, duration))
        })
    }
}

impl Studio {
    pub(crate) fn start_scan(&mut self) {
        if self.scanner.running() || self.file_job.is_some() || self.has_scan_modal() {
            return;
        }
        let Some(image) = self.snapshot().cloned() else {
            self.error("请先打开快照。");
            return;
        };
        match self.scanner.begin(image) {
            Ok(()) => self.notice("正在扫描快照"),
            Err(error) => {
                self.scanner.page_mut().auto = None;
                self.error(error);
            }
        }
    }

    pub(crate) fn poll_scan(&mut self, ctx: &egui::Context) {
        if self.tab != Tab::Scan || self.live.is_none() {
            self.scanner.page_mut().auto = None;
        }
        if let Some(reply) = self.scanner.finish(ctx) {
            match reply {
                Ok((Completion::Round(results, mode, show_hex), duration)) => {
                    let count = theme::format_count(results.len());
                    if let Err(error) = self.scanner.store(ScanRecord {
                        results,
                        mode,
                        duration: Some(duration),
                        show_hex,
                    }) {
                        self.scanner.page_mut().auto = None;
                        self.error(error);
                        return;
                    }
                    self.remember_scan_source();
                    let page = self.scanner.page_mut();
                    if page.result().is_some_and(Search::is_empty) {
                        page.auto = None;
                    }
                    if page.auto.is_some() {
                        page.auto = Some(Instant::now() + Duration::from_millis(page.interval));
                    }
                    self.notice(format!("扫描完成 · {count} 项匹配"));
                }
                Ok((Completion::Reference(path, image), _)) => {
                    if !self
                        .snapshot()
                        .is_some_and(|current| current.same_layout(&image))
                    {
                        self.error("参照与当前快照的起始地址或长度不一致。");
                        return;
                    }
                    self.remember_file(FileTask::OpenScanReference, &path, image.base());
                    let name = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .chars()
                        .take(48)
                        .collect();
                    self.scanner.modal = Some(dialogs::Dialog::reference(name, image, Some(path)));
                    self.tab = Tab::Scan;
                }
                Err(error) => {
                    self.scanner.page_mut().auto = None;
                    if matches!(error, Error::Cancelled) {
                        self.notice("扫描已取消");
                    } else {
                        self.error(format!("扫描失败 · {error}"));
                    }
                }
            }
        }
        if self.scanner.running() || self.file_job.is_some() || self.modal_open() {
            return;
        }
        if let Some(deadline) = self.scanner.page().auto {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if self
                    .snapshot()
                    .zip(self.scanner.result())
                    .is_some_and(|(current, result)| {
                        std::ptr::eq(current.bytes(), result.image().bytes())
                    })
                {
                    let page = self.scanner.page_mut();
                    page.auto = Some(Instant::now() + Duration::from_millis(page.interval));
                    ctx.request_repaint_after(Duration::from_millis(page.interval));
                } else {
                    self.start_scan();
                }
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
    }

    pub(crate) fn open_scan_reference(&mut self, path: PathBuf) {
        let Some(base) = self.scanner.result().map(|search| search.image().base()) else {
            self.error("请先完成一次扫描。");
            return;
        };
        self.scanner.page_mut().auto = None;
        if let Err(error) = self.scanner.launch(move |_| {
            let image = if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("cescan"))
            {
                Search::load(&path)?.image().clone()
            } else {
                Snapshot::load(&path, base)?
            };
            Ok(Completion::Reference(path, image))
        }) {
            self.error(error);
        }
    }

    pub(crate) fn export_scan_results(&mut self, path: PathBuf, overwrite: bool) {
        let (Some(result), Some(image)) =
            (self.scanner.result().cloned(), self.snapshot().cloned())
        else {
            self.error("请先完成扫描。");
            return;
        };
        self.scanner.page_mut().auto = None;
        let selection = &self.scanner.page().selection;
        let rows = if selection.is_empty() {
            ResultRows::all(result.len())
        } else {
            selection.clone()
        };
        self.save_worker(FileTask::ExportScanResults, path, overwrite, move |path| {
            result.export_csv(path, overwrite, &image, &rows, &Progress::default())
        });
    }
}
