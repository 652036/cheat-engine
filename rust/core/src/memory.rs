use crate::{Error, Result};
use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const MAX_SNAPSHOT_LEN: usize = 512 * 1024 * 1024;
const MAX_HISTORY_EDITS: usize = 64;
const HISTORY_BUDGET: usize = 64 * 1024 * 1024;

#[derive(Clone)]
/// 具有绝对基址的不可变字节快照。克隆共享字节存储。
pub struct Snapshot {
    base: u64,
    last: u64,
    bytes: Arc<Vec<u8>>,
}

impl Snapshot {
    pub fn new(base: u64, bytes: Vec<u8>) -> Result<Self> {
        let last = checked_last(base, bytes.len())?;
        Ok(Self {
            base,
            last,
            bytes: Arc::new(bytes),
        })
    }

    pub fn load(path: &Path, base: u64) -> Result<Self> {
        let file = open_regular(path)?;
        let metadata = file.metadata()?;
        let length = usize::try_from(metadata.len())
            .map_err(|_| Error::Invalid("快照大小不可超过 512 MiB".into()))?;
        checked_last(base, length)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|error| Error::Invalid(format!("无法为快照分配内存：{error}")))?;
        file.take(MAX_SNAPSHOT_LEN as u64 + 1)
            .read_to_end(&mut bytes)?;
        Self::new(base, bytes)
    }

    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        save_bytes(path, self.bytes(), overwrite)
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn last(&self) -> u64 {
        self.last
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// 要求起始地址位于快照内，即使请求的长度为零。
    pub fn read(&self, address: u64, len: usize) -> Result<&[u8]> {
        let offset = self.offset(address)?;
        if len > self.len() - offset {
            return Err(Error::Invalid(format!(
                "地址 {address:X} 开始的 {len} 字节超出快照边界"
            )));
        }
        Ok(&self.bytes[offset..offset + len])
    }

    pub fn offset(&self, address: u64) -> Result<usize> {
        if !(self.base..=self.last).contains(&address) {
            return Err(Error::Invalid(format!("地址 {address:X} 超出快照边界")));
        }
        Ok((address - self.base) as usize)
    }

    pub fn same_layout(&self, other: &Self) -> bool {
        self.base == other.base && self.len() == other.len()
    }
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Snapshot")
            .field("base", &self.base)
            .field("last", &self.last)
            .field("len", &self.len())
            .finish()
    }
}

fn checked_last(base: u64, len: usize) -> Result<u64> {
    if len == 0 {
        return Err(Error::Invalid("快照至少需要一个字节".into()));
    }
    if len > MAX_SNAPSHOT_LEN {
        return Err(Error::Invalid("快照大小不可超过 512 MiB".into()));
    }
    base.checked_add((len - 1) as u64)
        .ok_or_else(|| Error::Invalid("快照地址超出 64 位范围".into()))
}

/// Compare filesystem destinations before publishing a file of another format.
/// Resolve aliases of existing files and of the parent of a new file. Errors
/// other than a missing last component are returned to the calling workflow.
/// This is a preflight check, not a filesystem lock.
pub fn same_destination(left: &Path, right: &Path) -> Result<bool> {
    if left == right {
        return Ok(true);
    }
    let left = destination_path(left)?;
    let right = destination_path(right)?;
    if left == right {
        return Ok(true);
    }
    #[cfg(windows)]
    if let (Some(a), Some(b)) = (left.to_str(), right.to_str())
        && a.to_lowercase() == b.to_lowercase()
    {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = |path: &Path| match fs::metadata(path) {
            Ok(meta) => Ok(Some((meta.dev(), meta.ino()))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        };
        if let Some(identity) = metadata(&left)? {
            return Ok(Some(identity) == metadata(&right)?);
        }
    }
    Ok(false)
}

fn destination_path(path: &Path) -> Result<PathBuf> {
    match path.canonicalize() {
        Ok(resolved) => Ok(resolved),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let file = path
                .file_name()
                .ok_or_else(|| Error::Invalid("输出路径缺少文件名".into()))?;
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            Ok(parent.canonicalize()?.join(file))
        }
        Err(err) => Err(err.into()),
    }
}

/// 先写入同一目录的临时文件，再原子发布。默认情况下拒绝覆盖已有路径。
pub fn save_bytes(path: &Path, data: &[u8], overwrite: bool) -> Result<()> {
    save_with(path, overwrite, |file| {
        file.write_all(data)?;
        Ok(())
    })
}

pub(crate) fn open_regular(path: &Path) -> Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(Error::Invalid("输入必须是普通文件".into()));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::Invalid("输入必须是普通文件".into()));
    }
    Ok(file)
}

pub(crate) fn save_with(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    save_with_check(path, overwrite, write, || Ok(()))
}

/// Complete all potentially slow writes and synchronization before allowing
/// the caller to cancel publication of the temporary file.
pub(crate) fn save_with_check(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut File) -> Result<()>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    write(temporary.as_file_mut())?;
    temporary.as_file().sync_all()?;
    before_publish()?;
    if overwrite {
        temporary.persist(path).map_err(|error| error.error)?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Patch {
    pub address: u64,
    pub bytes: Vec<u8>,
}

struct Change {
    before: u128,
    after: u128,
    patches: Vec<Patch>,
    storage: usize,
}

impl Change {
    fn swap_bytes(&mut self, image: &mut Snapshot) {
        let base = image.base;
        let bytes = Arc::make_mut(&mut image.bytes);
        for patch in &mut self.patches {
            let offset = (patch.address - base) as usize;
            bytes[offset..offset + patch.bytes.len()].swap_with_slice(&mut patch.bytes);
        }
    }
}

/// 对快照进行批量编辑，维护有界撤销历史和上次保存的位置。
pub struct Editor {
    image: Snapshot,
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    history_storage: usize,
    revision: u128,
    latest_revision: u128,
    saved_revision: u128,
}

impl Editor {
    pub fn new(image: Snapshot) -> Self {
        Self {
            image,
            undo: VecDeque::new(),
            redo: Vec::new(),
            history_storage: 0,
            revision: 0,
            latest_revision: 0,
            saved_revision: 0,
        }
    }

    pub fn image(&self) -> &Snapshot {
        &self.image
    }

    /// 在更改前验证整批补丁。超过 64 MiB 历史预算的修改会清空撤销和重做记录。
    /// 返回值指示字节是否发生改变。
    pub fn apply(&mut self, mut patches: Vec<Patch>) -> Result<bool> {
        patches.sort_unstable_by_key(|patch| patch.address);
        let mut previous_end = 0;
        for patch in &patches {
            if patch.bytes.is_empty() {
                return Err(Error::Invalid("补丁至少需要一个字节".into()));
            }
            self.image.read(patch.address, patch.bytes.len())?;
            let offset = (patch.address - self.image.base) as usize;
            if offset < previous_end {
                return Err(Error::Invalid("补丁地址范围有重叠".into()));
            }
            previous_end = offset + patch.bytes.len();
        }

        let image = self.image.bytes();
        let base = self.image.base;
        patches.retain(|patch| {
            let offset = (patch.address - base) as usize;
            image[offset..offset + patch.bytes.len()] != patch.bytes
        });
        if patches.is_empty() {
            return Ok(false);
        }

        let after = self
            .latest_revision
            .checked_add(1)
            .ok_or_else(|| Error::Invalid("已达到编辑次数上限".into()))?;
        let mut change = Change {
            before: self.revision,
            after,
            storage: retained_storage(&mut patches),
            patches,
        };
        change.swap_bytes(&mut self.image);
        self.revision = after;
        self.latest_revision = after;

        if change.storage > HISTORY_BUDGET {
            self.undo.clear();
            self.redo.clear();
            self.history_storage = 0;
            return Ok(true);
        }
        for old in self.redo.drain(..) {
            self.history_storage -= old.storage;
        }
        self.history_storage += change.storage;
        self.undo.push_back(change);
        while self.undo.len() > MAX_HISTORY_EDITS || self.history_storage > HISTORY_BUDGET {
            self.history_storage -= self.undo.pop_front().expect("older changes exist").storage;
        }
        Ok(true)
    }

    /// 查看下一次撤销或重做将写入的字节，供调用方在改变快照及移动
    /// 历史游标前校验整批修改。返回的补丁属于编辑器，不产生额外拷贝。
    pub fn history_patches(&self, redo: bool) -> Option<&[Patch]> {
        let change = if redo {
            self.redo.last()
        } else {
            self.undo.back()
        };
        change.map(|change| change.patches.as_slice())
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut change) = self.undo.pop_back() else {
            return false;
        };
        change.swap_bytes(&mut self.image);
        self.revision = change.before;
        self.redo.push(change);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut change) = self.redo.pop() else {
            return false;
        };
        change.swap_bytes(&mut self.image);
        self.revision = change.after;
        self.undo.push_back(change);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    /// 保存成功后将当前版本标记为已保存。
    pub fn mark_clean(&mut self) {
        self.saved_revision = self.revision;
    }
}

fn retained_storage(patches: &mut Vec<Patch>) -> usize {
    patches.shrink_to_fit();
    let payload = patches
        .iter_mut()
        .map(|patch| {
            patch.bytes.shrink_to_fit();
            patch.bytes.capacity()
        })
        .sum::<usize>();
    payload + patches.capacity() * size_of::<Patch>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_inclusive_address_boundaries() {
        assert!(Snapshot::new(0, vec![]).is_err());
        assert!(Snapshot::new(u64::MAX, vec![0, 1]).is_err());
        let image = Snapshot::new(u64::MAX - 1, vec![7, 8]).unwrap();
        assert_eq!(image.last(), u64::MAX);
        assert_eq!(image.read(u64::MAX, 1).unwrap(), [8]);
        assert!(image.read(u64::MAX, 0).unwrap().is_empty());
        assert!(image.read(u64::MAX, 2).is_err());
        assert!(image.read(u64::MAX - 2, 0).is_err());
        assert!(image.read(u64::MAX - 1, usize::MAX).is_err());
        assert!(image.same_layout(&Snapshot::new(u64::MAX - 1, vec![0, 0]).unwrap()));
        assert!(!image.same_layout(&Snapshot::new(u64::MAX, vec![7]).unwrap()));
        assert!(checked_last(0, MAX_SNAPSHOT_LEN + 1).is_err());
    }

    #[test]
    fn saves_atomically_and_preserves_existing_files_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.bin");
        save_bytes(&path, &[1, 2], false).unwrap();
        assert!(matches!(
            save_bytes(&path, &[3], false),
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists
        ));
        let image = Snapshot::load(&path, 16).unwrap();
        assert_eq!(image.bytes(), [1, 2]);
        Snapshot::new(16, vec![3])
            .unwrap()
            .save(&path, true)
            .unwrap();
        assert_eq!(Snapshot::load(&path, 16).unwrap().bytes(), [3]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_streaming_save_leaves_existing_file_intact() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("memory.bin");
        save_bytes(&path, &[1, 2], false).unwrap();
        assert!(
            save_with(&path, true, |file| {
                file.write_all(&[3])?;
                Err(Error::Cancelled)
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), [1, 2]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_one_concurrent_non_overwriting_save_succeeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("race.bin");
        let barrier = std::sync::Barrier::new(8);
        let winner = std::thread::scope(|scope| {
            (1..=8)
                .map(|value| {
                    let path = &path;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let bytes = vec![value; 1024];
                        barrier.wait();
                        (value, save_bytes(path, &bytes, false))
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .filter_map(|worker| match worker.join().unwrap() {
                    (value, Ok(())) => Some(value),
                    (_, Err(Error::Io(error)))
                        if error.kind() == std::io::ErrorKind::AlreadyExists =>
                    {
                        None
                    }
                    (_, Err(error)) => panic!("{error}"),
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(winner.len(), 1);
        assert_eq!(fs::read(&path).unwrap(), vec![winner[0]; 1024]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_files_over_the_snapshot_size_limit_before_reading() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        assert!(matches!(
            Snapshot::load(file.path(), 0),
            Err(Error::Invalid(_))
        ));
        file.as_file_mut()
            .set_len(MAX_SNAPSHOT_LEN as u64 + 1)
            .unwrap();
        assert!(matches!(
            Snapshot::load(file.path(), 0),
            Err(Error::Invalid(_))
        ));
    }

    fn patch(address: u64, bytes: &[u8]) -> Patch {
        Patch {
            address,
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn rejects_a_whole_patch_batch_if_one_range_is_invalid() {
        let mut editor = Editor::new(Snapshot::new(100, vec![0; 4]).unwrap());
        assert!(
            editor
                .apply(vec![patch(100, &[1]), patch(104, &[4])])
                .is_err()
        );
        assert!(
            editor
                .apply(vec![patch(101, &[0]), patch(100, &[1, 2])])
                .is_err()
        );
        assert!(editor.apply(vec![patch(100, &[])]).is_err());
        assert!(!editor.apply(vec![patch(103, &[0])]).unwrap());
        assert_eq!(editor.image().bytes(), [0; 4]);
        assert!(!editor.can_undo());
        assert!(!editor.is_dirty());
    }

    #[test]
    fn edit_history_tracks_the_saved_revision_and_preserves_shared_snapshots() {
        let image = Snapshot::new(100, vec![0; 4]).unwrap();
        let mut editor = Editor::new(image.clone());
        assert!(
            editor
                .apply(vec![patch(102, &[3, 4]), patch(100, &[1])])
                .unwrap()
        );
        assert_eq!(image.bytes(), [0; 4]);
        assert_eq!(editor.image().bytes(), [1, 0, 3, 4]);
        editor.mark_clean();
        assert!(!editor.is_dirty());
        assert!(editor.undo());
        assert!(editor.is_dirty());
        assert_eq!(editor.image().bytes(), [0; 4]);
        assert!(editor.can_redo());
        assert!(!editor.apply(vec![patch(101, &[0])]).unwrap());
        assert!(editor.redo());
        assert!(!editor.is_dirty());
        assert!(!editor.can_redo());

        assert!(editor.undo());
        assert!(editor.apply(vec![patch(101, &[2])]).unwrap());
        assert!(!editor.can_redo());
        assert!(editor.is_dirty());
        assert_eq!(editor.image().bytes(), [0, 2, 0, 0]);
    }

    #[test]
    fn retains_a_bounded_number_of_edits() {
        let mut editor = Editor::new(Snapshot::new(0, vec![0]).unwrap());
        for value in 1..=MAX_HISTORY_EDITS as u8 + 4 {
            assert!(editor.apply(vec![patch(0, &[value])]).unwrap());
        }
        for _ in 0..MAX_HISTORY_EDITS {
            assert!(editor.undo());
        }
        assert!(!editor.undo());
        assert_eq!(editor.image().bytes(), [4]);
        for _ in 0..MAX_HISTORY_EDITS {
            assert!(editor.redo());
        }
        assert!(!editor.redo());
        assert_eq!(editor.image().bytes(), [MAX_HISTORY_EDITS as u8 + 4]);
    }

    #[test]
    fn oversized_edit_applies_but_clears_saved_patches() {
        let width = HISTORY_BUDGET + 1;
        let mut editor = Editor::new(Snapshot::new(0, vec![0; width]).unwrap());
        assert!(editor.apply(vec![patch(0, &[1])]).unwrap());
        assert!(editor.apply(vec![patch(1, &[2])]).unwrap());
        assert!(editor.undo());
        assert!(editor.can_undo());
        assert!(editor.can_redo());

        let mut bytes = vec![0; width];
        bytes[width - 1] = 3;
        assert!(editor.apply(vec![Patch { address: 0, bytes }]).unwrap());
        assert_eq!(editor.image().bytes()[width - 1], 3);
        assert!(editor.is_dirty());
        assert!(!editor.can_undo());
        assert!(!editor.can_redo());
        assert_eq!(editor.history_storage, 0);
    }
}
