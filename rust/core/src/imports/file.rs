use super::invalid;
use crate::{MAX_SNAPSHOT_LEN, Progress, Result, Snapshot};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

/// Pin the selected file until verification completes, including while a
/// desktop user is choosing the other inputs. Never reopen a remembered name.
#[derive(Clone, Debug)]
pub struct LegacyFile {
    path: PathBuf,
    stamp: Stamp,
    file: Arc<Mutex<File>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    inode: (u64, u64),
    #[cfg(unix)]
    change: (i64, i64),
    #[cfg(windows)]
    created: SystemTime,
}

impl Stamp {
    fn new(metadata: Metadata) -> Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(invalid("导入不接受重解析点"));
            }
        }
        if !metadata.is_file() {
            return Err(invalid("只允许读取本地普通文件，不能使用链接、目录或设备"));
        }
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
            #[cfg(unix)]
            inode: (metadata.dev(), metadata.ino()),
            #[cfg(unix)]
            change: (metadata.ctime(), metadata.ctime_nsec()),
            #[cfg(windows)]
            created: metadata.created()?,
        })
    }
}

impl LegacyFile {
    /// Open a user-selected regular file for reading. No directory enumeration.
    pub fn select(path: impl AsRef<Path>) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use std::path::{Component, Prefix};
            if !matches!(path.components().next(), Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
                || path.components().any(|c| matches!(c, Component::Normal(name) if name.to_string_lossy().contains(':')))
            {
                return Err(invalid("不接受网络路径、设备路径或备用数据流"));
            }
            // FILE_SHARE_READ, FILE_FLAG_OPEN_REPARSE_POINT. The held handle
            // prevents a writer or path replacement during preview/verification.
            options.share_mode(1).custom_flags(0x0020_0000);
        }
        let stamp = Stamp::new(fs::symlink_metadata(&path)?)?;
        let file = options.open(&path)?;
        let selected = Self {
            path,
            stamp,
            file: Arc::new(Mutex::new(file)),
        };
        selected.verify()?;
        Ok(selected)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn size(&self) -> u64 {
        self.stamp.size
    }

    pub fn snapshot(&self, base: u64, progress: &Progress) -> Result<Snapshot> {
        Snapshot::new(base, self.read(MAX_SNAPSHOT_LEN, progress)?)
    }

    /// Check both the open handle and its name. A selection is invalidated
    /// by a rename, a same-length rewrite or a change of file attributes.
    pub fn verify(&self) -> Result<()> {
        let file = self.file.lock().map_err(|_| invalid("文件读取已中断"))?;
        self.check(&file)
    }

    fn check(&self, file: &File) -> Result<()> {
        if Stamp::new(file.metadata()?)? != self.stamp
            || Stamp::new(fs::symlink_metadata(&self.path)?)? != self.stamp
        {
            return Err(invalid("导入文件已被替换或修改，请重新选择"));
        }
        Ok(())
    }

    pub(super) fn same_file(&self, other: &Self) -> bool {
        #[cfg(unix)]
        {
            self.stamp.inode == other.stamp.inode
        }
        #[cfg(not(unix))]
        {
            self.path == other.path
        }
    }

    pub(super) fn name(&self) -> Result<&str> {
        self.path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("文件名须为有效的 Unicode 文本"))
    }

    pub(super) fn require_sibling(&self, other: &Self) -> Result<()> {
        if self.same_file(other) || self.path.parent() != other.path.parent() {
            return Err(invalid("请选择同一目录中不同的配套文件"));
        }
        Ok(())
    }

    pub(super) fn read(&self, limit: usize, progress: &Progress) -> Result<Vec<u8>> {
        if self.size() > limit as u64 {
            return Err(invalid(format!("所选文件超过 {limit} 字节的导入上限")));
        }
        self.prefix(self.size() as usize, progress)
    }

    pub(super) fn prefix(&self, len: usize, progress: &Progress) -> Result<Vec<u8>> {
        progress.check()?;
        let mut file = self.file.lock().map_err(|_| invalid("文件读取已中断"))?;
        self.check(&file)?;
        if self.size() < len as u64 {
            return Err(invalid("所选文件不完整"));
        }
        file.rewind()?;
        let mut buf = Vec::new();
        buf.try_reserve_exact(len)
            .map_err(|_| invalid("无法分配导入缓冲区"))?;
        buf.resize(len, 0);
        for block in buf.chunks_mut(1024 * 1024) {
            progress.check()?;
            file.read_exact(block)?;
        }
        self.check(&file)?;
        Ok(buf)
    }
}
