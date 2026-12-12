//! Startup and desktop-file association share the same checked, inert opens.
use super::FileTask;
use crate::{Result, Studio, invalid};
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    Empty,
    Tutorial,
    Document(FileTask, PathBuf, u64),
}

impl Launch {
    pub(crate) fn parse(
        args: impl IntoIterator<Item = std::ffi::OsString>,
    ) -> Result<Option<Self>> {
        let mut args = args.into_iter();
        let Some(command) = args.next() else {
            return Ok(Some(Self::Empty));
        };
        let arg = command.to_str().unwrap_or("");
        let launch = match arg {
            "--help" | "-h" => {
                println!(
                    "ce-rs [文件 | --tutorial | --open <路径> [--base <十六进制基址>] | --live <路径> | --debug <路径> | --session <路径> | --workspace <路径> | --table <路径> | --dump <路径> | --managed <路径> | --script <路径>]"
                );
                return Ok(None);
            }
            "--version" | "-V" => {
                println!("ce-rs {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--tutorial" => Self::Tutorial,
            "--open" | "--live" | "--debug" | "--session" | "--workspace" | "--table"
            | "--dump" | "--managed" | "--script" => {
                let path = args
                    .next()
                    .filter(|p| !p.is_empty())
                    .ok_or_else(|| invalid(format!("请为 {arg} 指定路径。")))?;
                let task = match arg {
                    "--live" => FileTask::ConnectLive,
                    "--debug" => FileTask::OpenDebug,
                    "--session" => FileTask::OpenScanSession,
                    "--workspace" => FileTask::OpenScanWorkspace,
                    "--table" => FileTask::ImportTable,
                    "--dump" => FileTask::OpenDump,
                    "--managed" => FileTask::OpenManaged,
                    "--script" => FileTask::OpenScript,
                    _ => FileTask::OpenSnapshot,
                };
                let base = if task == FileTask::OpenSnapshot {
                    match args.next() {
                        Some(key) if key == "--base" => ce_core::parse_address(
                            args.next()
                                .as_deref()
                                .and_then(|s| s.to_str())
                                .ok_or_else(|| invalid("请为 --base 指定十六进制基址。"))?,
                        )?,
                        Some(_) => return Err(invalid("打开快照支持可选的 --base 参数。")),
                        None => 0,
                    }
                } else {
                    0
                };
                Self::Document(task, path.into(), base)
            }
            _ if arg.starts_with('-') => {
                return Err(invalid("未知参数。使用 --help 查看启动选项。"));
            }
            _ => {
                let path = PathBuf::from(command);
                Self::Document(FileTask::for_path(&path), path, 0)
            }
        };
        if args.next().is_some() {
            return Err(invalid("多余的启动参数。"));
        }
        Ok(Some(launch))
    }

    pub(crate) fn run(self, studio: &mut Studio) {
        match self {
            Self::Empty => {}
            Self::Tutorial => studio.start_tutorial(),
            Self::Document(task, path, base) => studio.execute_file_task(task, path, base),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_launch_selects_explicit_source() -> Result<()> {
        let args = ["--open", "中文路径.bin", "--base", "FF00"];
        assert_eq!(
            Launch::parse(args.into_iter().map(Into::into))?,
            Some(Launch::Document(
                FileTask::OpenSnapshot,
                "中文路径.bin".into(),
                0xFF00
            ))
        );
        for args in [
            vec!["--live"],
            vec!["--tutorial", "extra"],
            vec!["--debug", "x", "--base", "0"],
            vec!["--open", "x", "--base", "FF00G"],
            vec!["--unsupported"],
        ] {
            assert!(Launch::parse(args.into_iter().map(Into::into)).is_err());
        }
        Ok(())
    }

    #[test]
    fn explicit_open_beats_file_association() -> Result<()> {
        for (args, task) in [
            (vec!["data.ct"], FileTask::ImportTable),
            (vec!["--open", "data.ct"], FileTask::OpenSnapshot),
            (vec!["--debug", "program.cedbg"], FileTask::OpenDebug),
            (vec!["--session", "初次.cescan"], FileTask::OpenScanSession),
            (vec!["--script", "sample.lua"], FileTask::OpenScript),
            (vec!["--managed", "example.dll"], FileTask::OpenManaged),
            (vec!["example.class"], FileTask::OpenManaged),
            (vec!["--open", "example.class"], FileTask::OpenSnapshot),
            (
                vec!["--workspace", "复查.cework"],
                FileTask::OpenScanWorkspace,
            ),
        ] {
            let path = PathBuf::from(*args.last().unwrap());
            assert_eq!(
                Launch::parse(args.into_iter().map(Into::into))?,
                Some(Launch::Document(task, path, 0))
            );
        }
        Ok(())
    }
}
