use std::path::Path;

/// Each operation has one name and file type across the main menu, keyboard
/// dispatcher, picker, and recent files. "Save" always means Save As.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileTask {
    OpenSnapshot,
    OpenNext,
    SaveSnapshot,
    OpenScanWorkspace,
    SaveScanWorkspace,
    SaveScanReference,
    OpenScanSession,
    OpenScanReference,
    SaveScanSession,
    ExportScanResults,
    ImportTable,
    ExportTable,
    ConnectLive,
    OpenAnalysis,
    OpenManaged,
    ImportStructure,
    ExportStructure,
    OpenPointerComparison,
    OpenPointers,
    ImportLegacyPointers,
    ImportLegacyScan,
    ImportLegacyValues,
    SavePointers,
    OpenDebug,
    SaveTrace,
    OpenScript,
    SaveScript,
    ImportPlugin,
    OpenDump,
    CompareSnapshot,
    SaveSelection,
}

struct Spec {
    label: &'static str,
    save_as: Option<&'static str>,
    extensions: &'static [&'static str],
}

impl FileTask {
    fn spec(self) -> Spec {
        let open = |label, extensions| Spec {
            label,
            save_as: None,
            extensions,
        };
        let save = |label, name, extensions| Spec {
            label,
            save_as: Some(name),
            extensions,
        };
        match self {
            Self::OpenSnapshot => open("打开快照", &[]),
            Self::OpenNext => open("载入下一份快照", &[]),
            Self::SaveSnapshot => save("另存快照", "snapshot.bin", &["bin"]),
            Self::OpenScanReference => open("打开扫描参照", &[]),
            Self::OpenScanWorkspace => open("打开扫描工作区", &["cework"]),
            Self::SaveScanWorkspace => save("保存扫描工作区", "workspace.cework", &["cework"]),
            Self::SaveScanReference => save("另存扫描参照", "reference.bin", &["bin"]),
            Self::OpenScanSession => open("打开扫描会话", &["cescan"]),
            Self::SaveScanSession => save("保存扫描会话", "scan.cescan", &["cescan"]),
            Self::ExportScanResults => save("导出扫描结果", "results.csv", &["csv"]),
            Self::ImportTable => open("导入地址表", &["CT", "ct"]),
            Self::ExportTable => save("导出地址表", "addresses.CT", &["CT", "ct"]),
            Self::ConnectLive => open("连接协作缓冲区", &["ce-debug", "cebuf"]),
            Self::OpenAnalysis => open("选择分析文件", &[]),
            Self::OpenManaged => open("选择托管文件", &["class", "exe", "dll"]),
            Self::ImportStructure => open("导入结构布局", &["CSX", "csx", "CT", "ct"]),
            Self::ExportStructure => save("导出结构布局", "structure.CSX", &["CSX", "csx"]),
            Self::OpenPointerComparison => open("打开指针对比快照", &[]),
            Self::OpenPointers => open("打开指针结果", &["ceptr"]),
            Self::ImportLegacyPointers => open("导入原版 CE 指针结果", &["ptr", "PTR"]),
            Self::ImportLegacyScan => open("导入原版 CE 扫描结果", &[]),
            Self::ImportLegacyValues => open("选择配套数据文件", &[]),
            Self::SavePointers => save("保存指针结果", "pointers.ceptr", &["ceptr"]),
            Self::OpenDebug => open("打开调试目标或轨迹", &["cedbg", "cetrace"]),
            Self::SaveTrace => save("保存调试轨迹", "trace.cetrace", &["cetrace"]),
            Self::OpenScript => open("打开 Lua 脚本", &["lua"]),
            Self::SaveScript => save("另存 Lua 脚本", "script.lua", &["lua"]),
            Self::ImportPlugin => open("导入扩展清单", &["json"]),
            Self::OpenDump => open("打开转储", &["dmp", "mdmp", "core", "elf"]),
            Self::CompareSnapshot => open("选择对比快照", &[]),
            Self::SaveSelection => save("另存选区", "selection.bin", &["bin"]),
        }
    }

    pub(crate) fn title(self) -> &'static str {
        self.spec().label
    }

    pub(crate) fn save(self) -> bool {
        self.spec().save_as.is_some()
    }

    pub(super) fn default_name(self) -> &'static str {
        self.spec().save_as.unwrap_or("")
    }

    pub(super) fn needs_base(self) -> bool {
        matches!(self, Self::OpenSnapshot | Self::OpenNext)
    }

    pub(super) fn filters(self) -> &'static [&'static str] {
        self.spec().extensions
    }

    pub(super) fn extension(self) -> Option<&'static str> {
        if self.save() {
            self.filters().first().copied()
        } else {
            None
        }
    }

    pub(super) fn confirm_label(self) -> &'static str {
        match self {
            Self::ImportTable => "导入 CT",
            Self::ImportStructure => "导入布局",
            Self::ConnectLive => "连接",
            _ if self.save() => "保存到此处",
            _ => "打开文件",
        }
    }

    /// Dropping or passing a script can only open it in the editor. Endpoint
    /// files are never inferred as live connections from an ambiguous suffix.
    pub(crate) fn for_path(path: &Path) -> Self {
        match path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "ct" => Self::ImportTable,
            "csx" => Self::ImportStructure,
            "cescan" => Self::OpenScanSession,
            "cework" => Self::OpenScanWorkspace,
            "ceptr" => Self::OpenPointers,
            "ptr" => Self::ImportLegacyPointers,
            "lua" => Self::OpenScript,
            "cedbg" | "cetrace" => Self::OpenDebug,
            "ce-debug" | "cebuf" => Self::ConnectLive,
            "dmp" | "mdmp" | "core" => Self::OpenDump,
            "class" => Self::OpenManaged,
            "exe" | "dll" | "so" | "elf" | "dylib" => Self::OpenAnalysis,
            _ => Self::OpenSnapshot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_classified_case_insensitively_and_never_execute_content() {
        for (name, kind) in [
            ("记录.Ct", FileTask::ImportTable),
            ("macro.LUA", FileTask::OpenScript),
            ("系统快照.CeScAn", FileTask::OpenScanSession),
            ("未命名", FileTask::OpenSnapshot),
            ("layout.CSX", FileTask::ImportStructure),
            ("unknown.json", FileTask::OpenSnapshot),
            ("sample.exe", FileTask::OpenAnalysis),
            ("sample.dll", FileTask::OpenAnalysis),
            ("example.ClAsS", FileTask::OpenManaged),
            ("工作区.CEWORK", FileTask::OpenScanWorkspace),
            ("结果.PTR", FileTask::ImportLegacyPointers),
        ] {
            assert_eq!(FileTask::for_path(Path::new(name)), kind);
        }
    }

    #[test]
    fn default_names_and_output_extensions_agree() {
        use FileTask::*;
        for task in [
            SaveSnapshot,
            SaveScanSession,
            SaveScanWorkspace,
            SaveScanReference,
            ExportScanResults,
            ExportTable,
            ExportStructure,
            SavePointers,
            SaveTrace,
            SaveScript,
            SaveSelection,
        ] {
            assert!(task.save());
            assert_eq!(
                Path::new(task.default_name())
                    .extension()
                    .and_then(|s| s.to_str()),
                task.extension()
            );
        }
    }
}
