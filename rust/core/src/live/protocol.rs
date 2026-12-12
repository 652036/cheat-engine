use super::{LIVE_MAX_BYTES, LiveRange, LiveReceipt, LiveState, validate_ranges};
use crate::{Error, Result, Snapshot};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"CERDBG01";
const PREFIX_LEN: usize = 40;
const RANGE_LEN: usize = 12;
const CHECKSUM_LEN: usize = 8;
const RECORD_PREFIX: usize = 20;
const STATE_PREFIX: usize = 9;
const REQUEST_PREFIX: usize = 12;
pub(super) const MAX_RANGES: usize = 128;
pub(super) const MAX_PATCHES: usize = 1024;
const HEADER_LEN: usize = PREFIX_LEN + RANGE_LEN * MAX_RANGES + CHECKSUM_LEN;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub id: [u8; 16],
    pub base: u64,
    pub len: usize,
    pub writable: Vec<LiveRange>,
}

impl Header {
    pub fn file_len(&self) -> u64 {
        self.request_offset() + RECORD_PREFIX as u64 + self.request_capacity() as u64
    }

    fn state_capacity(&self) -> usize {
        STATE_PREFIX + self.len
    }

    fn state_offset(&self, slot: u64) -> u64 {
        HEADER_LEN as u64 + slot * (RECORD_PREFIX + self.state_capacity()) as u64
    }

    fn request_capacity(&self) -> usize {
        REQUEST_PREFIX + MAX_PATCHES * RANGE_LEN + self.len
    }

    fn request_offset(&self) -> u64 {
        self.state_offset(2)
    }

    pub fn write(&self, file: &File) -> Result<()> {
        let mut bytes = Vec::with_capacity(HEADER_LEN);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&self.id);
        bytes.extend_from_slice(&self.base.to_le_bytes());
        bytes.extend_from_slice(&(self.len as u32).to_le_bytes());
        bytes.extend_from_slice(&(self.writable.len() as u32).to_le_bytes());
        for range in &self.writable {
            bytes.extend_from_slice(&range.address.to_le_bytes());
            bytes.extend_from_slice(&(range.len as u32).to_le_bytes());
        }
        bytes.resize(HEADER_LEN - CHECKSUM_LEN, 0);
        bytes.extend_from_slice(&checksum(&bytes).to_le_bytes());
        write_at(file, 0, &bytes)?;
        Ok(())
    }

    pub fn read(file: &File) -> Result<Self> {
        let file_len = file.metadata()?.len();
        if file_len < HEADER_LEN as u64 {
            return Err(invalid("实时文件的头部不完整"));
        }
        let mut bytes = [0; HEADER_LEN];
        read_at(file, 0, &mut bytes)?;
        if &bytes[..MAGIC.len()] != MAGIC {
            return Err(invalid("无法识别实时文件的格式或版本"));
        }
        let (body, hash) = bytes.split_at(HEADER_LEN - CHECKSUM_LEN);
        if u64_at(hash, 0) != checksum(body) {
            return Err(invalid("实时文件的头部校验失败"));
        }
        let id = bytes[8..24].try_into().unwrap();
        let base = u64_at(&bytes, 24);
        let len = u32_at(&bytes, 32) as usize;
        let count = u32_at(&bytes, 36) as usize;
        if !(1..=LIVE_MAX_BYTES).contains(&len)
            || base.checked_add(len as u64 - 1).is_none()
            || count > MAX_RANGES
        {
            return Err(invalid("实时文件的缓冲区尺寸或可写范围无效"));
        }
        let writable = bytes[PREFIX_LEN..PREFIX_LEN + count * RANGE_LEN]
            .as_chunks::<RANGE_LEN>()
            .0
            .iter()
            .map(|range| LiveRange {
                address: u64_at(range, 0),
                len: u32_at(range, 8) as usize,
            })
            .collect::<Vec<_>>();
        validate_ranges(base, len, &writable)?;
        let header = Self {
            id,
            base,
            len,
            writable,
        };
        if file_len != header.file_len() {
            return Err(invalid("实时文件的尺寸与协议头部不一致"));
        }
        Ok(header)
    }

    pub fn verify(&self, file: &File) -> Result<()> {
        if &Self::read(file)? != self {
            return Err(invalid("实时文件头部发生变化"));
        }
        Ok(())
    }

    pub fn read_state(&self, file: &File) -> Result<LiveState> {
        let mut slots = [(0, self.state_offset(0)), (0, self.state_offset(1))];
        for (tag, offset) in &mut slots {
            let mut bytes = [0; 8];
            read_at(file, *offset, &mut bytes)?;
            *tag = u64_at(&bytes, 0);
        }
        slots.sort_unstable_by_key(|slot| std::cmp::Reverse(slot.0));
        for (tag, offset) in slots {
            if tag == 0 {
                break;
            }
            let Some((generation, bytes)) = read_record(file, offset, self.state_capacity())?
            else {
                continue;
            };
            if bytes.len() != self.state_capacity() {
                continue;
            }
            let request_id = u64_at(&bytes, 0);
            // Each processed request publishes a new generation, starting from generation one.
            if request_id >= generation {
                continue;
            }
            let receipt = match (request_id, bytes[8]) {
                (0, 0) => None,
                (1.., 1) => Some(LiveReceipt {
                    request_id,
                    accepted: true,
                }),
                (1.., 2) => Some(LiveReceipt {
                    request_id,
                    accepted: false,
                }),
                _ => continue,
            };
            return Ok(LiveState {
                snapshot: Snapshot::new(self.base, bytes[STATE_PREFIX..].to_vec())?,
                generation,
                writable: self.writable.clone(),
                receipt,
            });
        }
        Err(invalid("实时文件没有完整的缓冲区记录"))
    }

    pub fn write_state(&self, file: &File, state: &LiveState) -> Result<()> {
        let mut bytes = Vec::with_capacity(self.state_capacity());
        let (request, status) = match state.receipt {
            None => (0, 0),
            Some(receipt) => (receipt.request_id, if receipt.accepted { 1 } else { 2 }),
        };
        bytes.extend_from_slice(&request.to_le_bytes());
        bytes.push(status);
        bytes.extend_from_slice(state.snapshot.bytes());
        write_record(
            file,
            self.state_offset(state.generation % 2),
            state.generation,
            &bytes,
        )
    }

    pub fn read_request(&self, file: &File) -> Result<Option<(u64, Vec<u8>)>> {
        read_record(file, self.request_offset(), self.request_capacity())
    }

    pub fn write_request(&self, file: &File, request_id: u64, bytes: &[u8]) -> Result<()> {
        write_record(file, self.request_offset(), request_id, bytes)
    }
}

pub(crate) fn open_endpoint(path: &Path, writable: bool) -> Result<File> {
    check_endpoint_path(path)?;
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("实时端点必须是普通文件"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("实时端点必须是普通文件"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("实时端点不能是重解析点"));
        }
    }
    Ok(file)
}

pub(crate) fn check_endpoint_path(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                return Err(invalid("实时端点需要本地文件路径"));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

pub(crate) fn locked<T>(
    file: &File,
    exclusive: bool,
    operation: impl FnOnce(&File) -> Result<T>,
) -> Result<T> {
    let attempt = if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    };
    match attempt {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
        }
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    // Drop also releases the lock if an operation panics.
    let _lock = FileLock(file);
    operation(file)
}

struct FileLock<'a>(&'a File);

impl Drop for FileLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) fn read_record(
    file: &File,
    offset: u64,
    capacity: usize,
) -> Result<Option<(u64, Vec<u8>)>> {
    let mut prefix = [0; RECORD_PREFIX];
    read_at(file, offset, &mut prefix)?;
    let tag = u64_at(&prefix, 0);
    let len = u32_at(&prefix, 16) as usize;
    if tag == 0 || len > capacity {
        return Ok(None);
    }
    let mut bytes = vec![0; len];
    read_at(file, offset + RECORD_PREFIX as u64, &mut bytes)?;
    if u64_at(&prefix, 8) != record_checksum(tag, &bytes) {
        return Ok(None);
    }
    Ok(Some((tag, bytes)))
}

pub(crate) fn write_record(file: &File, offset: u64, tag: u64, bytes: &[u8]) -> Result<()> {
    // Only a committed tag associates the payload and checksum with this record.
    write_at(file, offset, &0_u64.to_le_bytes())?;
    file.sync_data()?;
    let mut body = Vec::with_capacity(RECORD_PREFIX - 8 + bytes.len());
    body.extend_from_slice(&record_checksum(tag, bytes).to_le_bytes());
    body.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    body.extend_from_slice(bytes);
    write_at(file, offset + 8, &body)?;
    file.sync_data()?;
    let commit = write_at(file, offset, &tag.to_le_bytes()).and_then(|()| file.sync_data());
    confirm_commit(file, offset, tag, bytes, commit)
}

fn confirm_commit(
    file: &File,
    offset: u64,
    tag: u64,
    bytes: &[u8],
    commit: io::Result<()>,
) -> Result<()> {
    let Err(error) = commit else {
        return Ok(());
    };
    // The synchronized body preceded the commit tag. A tag-write or sync error can still
    // leave the complete record visible to other participants after we unlock the file.
    match read_record(file, offset, bytes.len()) {
        Ok(Some((observed, payload))) if observed == tag && payload == bytes => Ok(()),
        Ok(_) => Err(error.into()),
        Err(verification) => Err(io::Error::other(UnknownCommit {
            tag,
            error,
            verification,
        })
        .into()),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("无法确定实时记录 {tag} 是否已提交（{error}。重新读取时出现 {verification}）")]
struct UnknownCommit {
    tag: u64,
    error: io::Error,
    verification: Error,
}

pub(super) fn is_unknown_commit(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.get_ref().is_some_and(|cause| cause.is::<UnknownCommit>()))
}

pub(crate) fn read_at(mut file: &File, offset: u64, output: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(output)
}

pub(crate) fn write_at(mut file: &File, offset: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(bytes)
}

fn record_checksum(tag: u64, data: &[u8]) -> u64 {
    let seed = checksum(&tag.to_le_bytes());
    digest(seed, data)
}

pub(super) fn checksum(data: &[u8]) -> u64 {
    digest(0xcbf2_9ce4_8422_2325, data)
}

fn digest(seed: u64, data: &[u8]) -> u64 {
    data.iter().fold(seed, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(super) fn u32_at(data: &[u8], start: usize) -> u32 {
    u32::from_le_bytes(data[start..start + 4].try_into().unwrap())
}

pub(super) fn u64_at(data: &[u8], start: usize) -> u64 {
    u64::from_le_bytes(data[start..start + 8].try_into().unwrap())
}

pub(super) fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

pub(crate) fn retry_lock<T>(mut task: impl FnMut() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    loop {
        match task() {
            Err(Error::Io(error))
                if error.kind() == ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_millis(350) =>
            {
                std::thread::sleep(Duration::from_millis(4));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LiveClient, LiveHost};

    #[test]
    fn reconciles_late_storage_errors_against_visible_commit() {
        fn sync_error() -> io::Result<()> {
            Err(io::Error::other("测试用同步错误"))
        }

        let file = tempfile::tempfile().unwrap();
        let bytes = b"checked record";
        write_record(&file, 0, 1, bytes).unwrap();
        assert!(confirm_commit(&file, 0, 1, bytes, sync_error()).is_ok());
        let rejected = confirm_commit(&file, 0, 2, bytes, sync_error()).unwrap_err();
        assert!(!is_unknown_commit(&rejected));
        file.set_len(3).unwrap();
        let unresolved = confirm_commit(&file, 0, 1, bytes, sync_error()).unwrap_err();
        assert!(is_unknown_commit(&unresolved));
    }

    #[test]
    fn invalid_newer_record_preserves_last_complete_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("interrupted.ce-debug");
        let original = Snapshot::new(0, vec![1, 1, 1]).unwrap();
        let mut host = LiveHost::create(&path, original, vec![]).unwrap();
        host.publish(Snapshot::new(0, vec![2, 2, 2]).unwrap())
            .unwrap();
        let client = LiveClient::connect(&path).unwrap();
        assert_eq!(client.read().unwrap().generation, 2);
        let file = open_endpoint(&path, true).unwrap();
        locked(&file, true, |file| {
            let header = Header::read(file)?;
            write_at(file, header.state_offset(0) + RECORD_PREFIX as u64, &[0xff])?;
            Ok(())
        })
        .unwrap();
        let recovered = client.read().unwrap();
        assert_eq!(recovered.generation, 1);
        assert_eq!(recovered.snapshot.bytes(), &[1, 1, 1]);
    }
}
