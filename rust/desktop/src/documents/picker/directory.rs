//! Browsing an unavailable directory should not freeze a running scan. Dropping
//! the dialog drops its receiver. A late result can never change a newer path.
use super::FileDialog;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
};

pub(super) const MAX_ITEMS: usize = 4096;

pub(super) struct Item {
    pub(super) path: PathBuf,
    pub(super) label: String,
    pub(super) directory: bool,
}

pub(super) type Listing = Receiver<io::Result<Vec<Item>>>;

fn read(directory: &Path) -> io::Result<Vec<Item>> {
    let mut items = Vec::new();
    for entry in fs::read_dir(directory)?.take(MAX_ITEMS + 1) {
        let entry = entry?;
        items.push(Item {
            path: entry.path(),
            label: entry.file_name().to_string_lossy().into_owned(),
            directory: entry.file_type().is_ok_and(|ty| ty.is_dir()),
        });
    }
    items.sort_unstable_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.label.cmp(&b.label))
    });
    Ok(items)
}

impl FileDialog {
    pub(super) fn refresh(&mut self) {
        let directory = self.directory.clone();
        self.items.clear();
        self.last_clicked = None;
        self.error = None;
        self.initialized = true;
        let (sender, receiver) = channel();
        match thread::Builder::new()
            .name("directory-listing".into())
            .spawn(move || {
                let _ = sender.send(read(&directory));
            }) {
            Ok(_) => self.listing = Some(receiver),
            Err(error) => {
                self.listing = None;
                self.error = Some(format!("无法读取目录 · {error}"));
            }
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(listing) = self.listing.as_ref() else {
            return;
        };
        match listing.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.error = Some("读取目录时发生错误。".into()),
            Ok(Err(error)) => self.error = Some(format!("无法读取目录 · {error}")),
            Ok(Ok(items)) => self.items = items,
        }
        self.listing = None;
    }

    pub(super) fn change_directory(&mut self, directory: PathBuf) {
        self.directory = directory;
        self.selected = None;
        if !self.task.save() || Path::new(&self.path_input).is_absolute() {
            self.path_input = self.task.default_name().to_owned();
        }
        self.refresh();
        self.focus_path = true;
    }

    pub(super) fn visible_items(&self) -> Vec<&Item> {
        let extensions = self.task.filters();
        self.items
            .iter()
            .take(MAX_ITEMS)
            .filter(|entry| {
                self.show_all
                    || extensions.is_empty()
                    || entry.directory
                    || entry.path.extension().is_some_and(|ext| {
                        extensions.iter().any(|typ| ext.eq_ignore_ascii_case(typ))
                    })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileTask;

    #[test]
    fn filter_keeps_directories_and_accepts_uppercase_types() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("甲.CT"), "")?;
        fs::write(root.path().join("乙.bin"), "")?;
        fs::create_dir(root.path().join("目录"))?;
        let mut dialog = FileDialog::new(
            FileTask::ImportTable,
            root.path().to_owned(),
            String::new(),
            String::new(),
        );
        dialog.items = read(root.path())?;
        assert_eq!(
            dialog
                .visible_items()
                .iter()
                .map(|i| i.label.as_str())
                .collect::<Vec<_>>(),
            ["目录", "甲.CT"]
        );
        dialog.show_all = true;
        assert_eq!(dialog.visible_items().len(), 3);
        Ok(())
    }
}
