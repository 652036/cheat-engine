//! Local source paths are UI metadata. They never enter a portable workspace.
use super::*;
use std::path::Path;

/// These non-empty snapshots have stable backing storage while retained by a
/// history entry or reference. Retire identities immediately on page mutation.
pub(super) struct Source {
    identity: usize,
    task: FileTask,
    path: PathBuf,
}

fn identity(image: &Snapshot) -> usize {
    image.bytes().as_ptr() as usize
}

impl Page {
    fn contains_image(&self, key: usize) -> bool {
        self.saved.iter().any(|item| identity(&item.image) == key)
            || self.history.iter().any(|record| {
                let search = &record.results;
                [
                    search.image(),
                    search.first_image(),
                    search.previous_image(),
                ]
                .into_iter()
                .any(|image| identity(image) == key)
            })
    }

    pub(super) fn prune_sources(&mut self) {
        if self.sources.is_empty() {
            return;
        }
        let mut sources = std::mem::take(&mut self.sources);
        sources.retain(|source| self.contains_image(source.identity));
        self.sources = sources;
    }

    pub(super) fn remember_source(&mut self, image: &Snapshot, task: FileTask, path: PathBuf) {
        let identity = identity(image);
        if !self.contains_image(identity) {
            return;
        }
        self.sources
            .retain(|s| s.identity != identity || s.task != task);
        self.sources.push(Source {
            identity,
            task,
            path,
        });
    }
}

impl Studio {
    pub(crate) fn mark_scan_session_saved(&mut self, path: PathBuf) {
        // Only a completed write transfers ownership. Compare paths after atomic
        // replacement so a separate hard link retaining the old file stays valid.
        for (index, page) in self.scanner.pages.iter_mut().enumerate() {
            if index != self.scanner.active
                && page
                    .session_path
                    .as_deref()
                    .is_some_and(|old| ce_core::same_destination(old, &path).unwrap_or(true))
            {
                // A separately saved workspace still contains this page.
                page.session_path = None;
                page.saved_cursor = None;
            }
        }
        self.scanner.mark_saved();
        self.scanner.page_mut().session_path = Some(path);
    }

    pub(crate) fn mark_scan_reference_saved(&mut self, path: PathBuf) {
        if let Some(image) = self.scanner.reference_image().cloned() {
            self.scanner
                .page_mut()
                .remember_source(&image, FileTask::SaveScanReference, path);
        }
    }

    pub(crate) fn remember_scan_source(&mut self) {
        if let (Some(image), Some(path)) = (self.snapshot().cloned(), self.active_path.as_ref()) {
            for page in &mut self.scanner.pages {
                page.remember_source(&image, FileTask::SaveSnapshot, path.clone());
            }
        }
    }

    pub(crate) fn scan_protected_files(&self) -> Vec<(FileTask, &Path)> {
        let mut files = self.pointer_protected_files();
        for page in &self.scanner.pages {
            files.extend(
                page.imported_paths
                    .iter()
                    .map(|path| (FileTask::ImportLegacyScan, path.as_path())),
            );
            if let Some(path) = page.session_path.as_deref() {
                files.push((FileTask::SaveScanSession, path));
            }
            files.extend(
                page.sources
                    .iter()
                    .map(|source| (source.task, source.path.as_path())),
            );
        }
        files
    }
}
