use super::MemoryView;
use crate::{FileTask, Studio, Tab};
use ce_core::{Error, Snapshot, save_bytes};
use eframe::egui;
use std::path::PathBuf;

pub(in crate::views) enum MemoryEvent {
    Compared(Snapshot, PathBuf),
    Saved(usize),
    Confirm(PathBuf, SaveRange),
}

#[derive(Clone)]
pub(in crate::views) struct SaveRange {
    image: Snapshot,
    address: u64,
    length: usize,
}

impl Studio {
    pub(crate) fn memory_reference_path(&self) -> Option<&std::path::Path> {
        self.views.memory.reference_path.as_deref()
    }

    pub(crate) fn compare_snapshot_file(&mut self, path: PathBuf) {
        let Some(source) = self.snapshot() else {
            self.error("请先打开快照。");
            return;
        };
        let (base, len) = (source.base(), source.len());
        self.tab = Tab::Memory;
        let view = &mut self.views.memory;
        let result = view.io.start("ce-compare-image", move || {
            let reference = Snapshot::load(&path, base)?;
            if reference.len() != len {
                return Err(Error::Invalid(
                    "两份快照的字节数不同，不能按偏移逐字节对比".into(),
                ));
            }
            Ok(MemoryEvent::Compared(reference, path))
        });
        if let Err(error) = result {
            self.error(error);
        }
    }

    pub(crate) fn save_selected_bytes(&mut self, path: PathBuf, overwrite: bool) {
        let range = if overwrite {
            self.views
                .memory
                .pending_save
                .take()
                .and_then(|(expected, range)| (expected == path).then_some(range))
        } else {
            self.snapshot()
                .and_then(|image| self.views.memory.save_range(image))
        };
        let Some(range) = range else {
            self.error("选区已失效，请重新选择。");
            return;
        };
        let result = self.views.memory.io.start("ce-save-selection", move || {
            let bytes = range.image.read(range.address, range.length)?;
            match save_bytes(&path, bytes, overwrite) {
                Ok(()) => Ok(MemoryEvent::Saved(range.length)),
                Err(Error::Io(error))
                    if !overwrite && error.kind() == std::io::ErrorKind::AlreadyExists =>
                {
                    Ok(MemoryEvent::Confirm(path, range))
                }
                Err(error) => Err(error),
            }
        });
        if let Err(error) = result {
            self.error(error);
        }
    }

    pub(in crate::views) fn poll_memory_io(&mut self, ctx: &egui::Context) {
        if self.confirmation.is_none() {
            self.views.memory.pending_save = None;
        }
        match self.views.memory.io.poll(ctx) {
            Some(Ok(MemoryEvent::Compared(reference, path))) => {
                self.views.memory.set_reference(Some(reference));
                self.views.memory.reference_path = Some(path);
                self.notice("已载入比较快照，变化的字节会突出显示");
            }
            Some(Ok(MemoryEvent::Saved(count))) => {
                self.notice(format!("已导出选区 · {count} 字节"))
            }
            Some(Ok(MemoryEvent::Confirm(path, range))) => {
                self.views.memory.pending_save = Some((path.clone(), range));
                self.confirm_overwrite(FileTask::SaveSelection, path);
            }
            Some(Err(error)) => self.error(error),
            None => {}
        }
    }
}

impl MemoryView {
    fn save_range(&self, image: &Snapshot) -> Option<SaveRange> {
        let (address, length) = self.selection()?;
        image.read(address, length).ok()?;
        Some(SaveRange {
            image: image.clone(),
            address,
            length,
        })
    }
}
