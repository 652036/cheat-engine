//! Window preferences are the only automatically persisted data. Never load a
//! target, execute an extension or re-arm a frozen record on startup.
use crate::{FileTask, Studio, invalid};
use ce_core::Result;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const VERSION: u8 = 1;
const MAX_RECENT: usize = 12;
const MAX_BYTES: usize = 256 * 1024;
pub(crate) const MIN_ZOOM: u16 = 75;
pub(crate) const MAX_ZOOM: u16 = 200;
pub(crate) const MAX_NUMERIC_PRESETS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FileKind {
    Snapshot,
    Workspace,
    Scan,
    Table,
    Pointers,
    Dump,
    Trace,
    Script,
    Layout,
    Analysis,
    Managed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Recent {
    kind: FileKind,
    pub(crate) path: PathBuf,
    #[serde(default)]
    pub(crate) base: u64,
}

impl Recent {
    pub(crate) fn task(&self) -> FileTask {
        match self.kind {
            FileKind::Snapshot => FileTask::OpenSnapshot,
            FileKind::Scan => FileTask::OpenScanSession,
            FileKind::Workspace => FileTask::OpenScanWorkspace,
            FileKind::Table => FileTask::ImportTable,
            FileKind::Pointers => FileTask::OpenPointers,
            FileKind::Dump => FileTask::OpenDump,
            FileKind::Trace => FileTask::OpenDebug,
            FileKind::Script => FileTask::OpenScript,
            FileKind::Layout => FileTask::ImportStructure,
            FileKind::Analysis => FileTask::OpenAnalysis,
            FileKind::Managed => FileTask::OpenManaged,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    version: u8,
    pub(crate) show_dock: bool,
    pub(crate) dock_height: f32,
    pub(crate) scan_width: f32,
    pub(crate) show_toolbar: bool,
    pub(crate) zoom_percent: u16,
    pub(crate) refresh_ms: u64,
    pub(crate) freeze_ms: u64,
    pub(crate) remember_files: bool,
    pub(crate) recent: Vec<Recent>,
    pub(crate) numeric_presets: Vec<ce_core::NumericFormat>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            show_dock: true,
            dock_height: 240.,
            scan_width: 365.,
            show_toolbar: true,
            zoom_percent: 100,
            refresh_ms: 420,
            freeze_ms: 350,
            remember_files: true,
            recent: Vec::new(),
            numeric_presets: Vec::new(),
        }
    }
}

impl Settings {
    fn normalize(&mut self) -> Result<()> {
        if self.version != VERSION {
            return Err(invalid("配置版本与当前程序不兼容。"));
        }
        self.zoom_percent = self.zoom_percent.clamp(MIN_ZOOM, MAX_ZOOM);
        self.numeric_presets.truncate(MAX_NUMERIC_PRESETS);
        self.scan_width = self.scan_width.clamp(280., 720.);
        self.dock_height = self.dock_height.clamp(130., 980.);
        self.refresh_ms = self.refresh_ms.clamp(100, 5000);
        self.freeze_ms = self.freeze_ms.clamp(100, 5000);
        if !self.remember_files {
            self.recent.clear();
        }
        self.recent
            .retain(|item| item.path.is_absolute() && item.path.as_os_str().len() <= 4096);
        self.recent.truncate(MAX_RECENT);
        Ok(())
    }

    pub(crate) fn reset_layout(&mut self) {
        let defaults = Self::default();
        self.show_dock = defaults.show_dock;
        self.dock_height = defaults.dock_height;
        self.scan_width = defaults.scan_width;
        self.show_toolbar = defaults.show_toolbar;
        self.zoom_percent = defaults.zoom_percent;
    }
}

impl Studio {
    pub(crate) fn remember_file(&mut self, task: FileTask, path: &Path, base: u64) {
        if !self.settings.remember_files {
            return;
        }
        let kind = match task {
            FileTask::OpenSnapshot | FileTask::OpenNext | FileTask::SaveSnapshot => {
                FileKind::Snapshot
            }
            FileTask::OpenScanSession | FileTask::SaveScanSession => FileKind::Scan,
            FileTask::OpenScanWorkspace | FileTask::SaveScanWorkspace => FileKind::Workspace,
            FileTask::SaveScanReference => FileKind::Snapshot,
            FileTask::ImportTable | FileTask::ExportTable => FileKind::Table,
            FileTask::OpenPointers | FileTask::SavePointers => FileKind::Pointers,
            FileTask::OpenDump => FileKind::Dump,
            FileTask::OpenDebug | FileTask::SaveTrace
                if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("cetrace")) =>
            {
                FileKind::Trace
            }
            FileTask::OpenScript | FileTask::SaveScript => FileKind::Script,
            FileTask::ImportStructure | FileTask::ExportStructure => FileKind::Layout,
            FileTask::OpenAnalysis => FileKind::Analysis,
            FileTask::OpenManaged => FileKind::Managed,
            _ => return,
        };
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        if path.as_os_str().len() > 4096 || path.to_str().is_none() {
            return;
        }
        let recent = &mut self.settings.recent;
        recent.retain(|item| item.path != path || item.kind != kind);
        recent.insert(0, Recent { kind, path, base });
        recent.truncate(MAX_RECENT);
    }
}

/// Absolute, per-user configuration directory. A relative environment value
/// must never make a downloaded project the settings directory.
pub(crate) fn config_dir() -> Option<PathBuf> {
    let absolute = |key| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = if cfg!(windows) {
        absolute("APPDATA")
    } else if cfg!(target_os = "macos") {
        absolute("HOME").map(|p| p.join("Library/Application Support"))
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")))
    }?;
    Some(base.join("ce-rs"))
}

/// Keeps a copy of the original bytes to avoid clobbering another instance's
/// changes on exit. A corrupt or newer file remains intact for recovery.
#[derive(Default)]
pub(super) struct Store {
    path: Option<PathBuf>,
    original: Option<Vec<u8>>,
    applied: Settings,
}

impl Store {
    pub(super) fn open() -> Result<(Self, Settings)> {
        let Some(directory) = config_dir() else {
            return Ok((Self::default(), Settings::default()));
        };
        Self::at(directory.join("settings.json"))
    }

    fn at(path: PathBuf) -> Result<(Self, Settings)> {
        let original = read(&path)?;
        let mut settings: Settings = original
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| invalid("无法识别设置内容。"))?
            .unwrap_or_default();
        settings.normalize()?;
        let store = Self {
            path: Some(path),
            original,
            applied: settings.clone(),
        };
        Ok((store, settings))
    }

    pub(super) fn save(&mut self, settings: &Settings) -> Result<()> {
        let Some(path) = self.path.as_ref() else {
            return Err(invalid("当前会话未启用设置文件。"));
        };
        if self.applied == *settings {
            return Ok(());
        }
        let mut value = settings.clone();
        value.normalize()?;
        let bytes =
            serde_json::to_vec_pretty(&value).map_err(|_| invalid("无法序列化工作台设置。"))?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid("设置文件过大，请清空最近项目。"));
        }
        if self.original != read(path)? {
            return Err(invalid("另一窗口已更改设置，当前设置仅在本次会话有效。"));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        ce_core::save_bytes(path, &bytes, self.original.is_some())?;
        self.original = Some(bytes);
        self.applied = value;
        Ok(())
    }
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(invalid("设置文件不是有效的普通文件或过大。"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("设置文件过大。"));
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persistent_options_use_checked_bounds_and_round_trip() -> Result<()> {
        let path = tempfile::tempdir()?;
        let file = path.path().join("ce-rs/settings.json");
        let (mut store, mut prefs) = Store::at(file.clone())?;
        prefs.scan_width = 0.;
        prefs.dock_height = 1500.;
        prefs.freeze_ms = 8;
        prefs.show_dock = false;
        store.save(&prefs)?;
        let (_, loaded) = Store::at(file)?;
        assert_eq!(loaded.scan_width, 280.);
        assert_eq!(loaded.dock_height, 980.);
        assert_eq!(loaded.freeze_ms, 100);
        assert!(!loaded.show_dock);
        Ok(())
    }

    #[test]
    fn numeric_presets_are_bounded_validated_and_compatible_with_old_settings() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("settings.json");
        fs::write(&path, br#"{"version":1,"show_dock":false}"#)?;
        let (mut store, mut state) = Store::at(path.clone())?;
        assert!(!state.show_dock && state.numeric_presets.is_empty());
        for decimals in 0..=ce_core::NumericFormat::MAX_DECIMALS {
            state.numeric_presets.push(ce_core::NumericFormat::new(
                ce_core::Kind::I32,
                true,
                decimals,
            )?);
        }
        store.save(&state)?;
        let (_, loaded) = Store::at(path.clone())?;
        assert_eq!(
            loaded.numeric_presets,
            state.numeric_presets[..MAX_NUMERIC_PRESETS]
        );
        let bad = br#"{"version":1,"numeric_presets":["i32be:99"]}"#;
        fs::write(&path, bad)?;
        assert!(Store::at(path.clone()).is_err());
        assert_eq!(fs::read(&path)?, bad);
        Ok(())
    }

    #[test]
    fn respect_newer_instances_and_bad_preferences() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("settings.json");
        let (mut store, mut prefs) = Store::at(path.clone())?;
        prefs.show_toolbar = false;
        let newer = br#"{"version":2}"#;
        fs::write(&path, newer)?;
        assert!(store.save(&prefs).is_err());
        assert!(Store::at(path.clone()).is_err());
        assert_eq!(fs::read(&path)?, newer);
        fs::write(&path, vec![0; MAX_BYTES + 1])?;
        assert!(Store::at(path).is_err());
        Ok(())
    }

    #[test]
    fn managed_files_round_trip_with_explicit_kind_and_read_old_settings() {
        let old = br#"{"version":1,"recent":[{"kind":"analysis","path":"demo.dll"}]}"#;
        let settings: Settings = serde_json::from_slice(old).unwrap();
        assert_eq!(settings.recent[0].task(), FileTask::OpenAnalysis);
        let mut app = Studio::default();
        app.remember_file(FileTask::OpenManaged, Path::new("demo.dll"), 0);
        let bytes = serde_json::to_vec(&app.settings).unwrap();
        let restored: Settings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.recent[0].task(), FileTask::OpenManaged);
    }

    #[test]
    fn recent_files_are_bounded_reordered_and_never_reconnect() {
        let mut app = Studio::default();
        for n in 1..=30 {
            app.remember_file(
                FileTask::OpenSnapshot,
                Path::new(&format!("快照 {n}.bin")),
                n,
            );
        }
        app.remember_file(FileTask::OpenSnapshot, Path::new("快照 21.bin"), 0x1234);
        app.remember_file(FileTask::ConnectLive, Path::new("private.ce-debug"), 0);
        app.remember_file(FileTask::OpenDebug, Path::new("private.cedbg"), 0);
        assert_eq!(app.settings.recent.len(), MAX_RECENT);
        assert!(app.settings.recent[0].path.ends_with("快照 21.bin"));
        assert_eq!(app.settings.recent[0].base, 0x1234);
        assert!(
            app.settings
                .recent
                .iter()
                .all(|item| item.task() == FileTask::OpenSnapshot)
        );
        app.settings.remember_files = false;
        app.settings.normalize().unwrap();
        app.remember_file(FileTask::ImportTable, Path::new("private.ct"), 0);
        assert!(app.settings.recent.is_empty());
    }
}
