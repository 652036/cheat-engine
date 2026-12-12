//! Explicitly shared debug buffers. Clients propose edits and the owner applies approved requests.

pub(crate) mod protocol;

use crate::{Error, Patch, Result, Snapshot};
use protocol::{
    Header, MAX_PATCHES, MAX_RANGES, check_endpoint_path, checksum, invalid, is_unknown_commit,
    locked, open_endpoint,
};
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum size of a buffer exposed through one endpoint.
pub const LIVE_MAX_BYTES: usize = 1024 * 1024;

/// An owner-approved byte range. Each patch must fit within one such range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveRange {
    pub address: u64,
    pub len: usize,
}

/// The owner's decision on one submitted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveReceipt {
    pub request_id: u64,
    pub accepted: bool,
}

/// A published buffer revision and the most recently processed request, if any.
#[derive(Clone, Debug)]
pub struct LiveState {
    pub snapshot: Snapshot,
    pub generation: u64,
    pub writable: Vec<LiveRange>,
    pub receipt: Option<LiveReceipt>,
}

/// A read and edit interface for an explicitly selected local endpoint.
#[derive(Clone, Debug)]
pub struct LiveClient {
    file: Arc<Mutex<File>>,
    header: Header,
    can_submit: bool,
}

impl LiveClient {
    /// Pinned endpoint identity for matching a buffer to an explicitly linked debugger.
    pub fn endpoint_id(&self) -> [u8; 16] {
        self.header.id
    }

    /// Open an endpoint and retain that file instance. Requires a complete initial revision.
    /// Read-only access is supported when opening the file for edits is denied.
    pub fn connect(path: &Path) -> Result<Self> {
        Self::connect_inner(path, false).map(|(client, _)| client)
    }

    /// Open an endpoint and read its first snapshot under one lock. A busy host
    /// is retried for up to 350 ms. Use this from a worker thread during setup.
    pub fn connect_snapshot(path: &Path) -> Result<(Self, LiveState)> {
        Self::connect_inner(path, true)
    }

    fn connect_inner(path: &Path, wait: bool) -> Result<(Self, LiveState)> {
        let (file, can_submit) = match open_endpoint(path, true) {
            Ok(file) => (file, true),
            Err(Error::Io(_)) => (open_endpoint(path, false)?, false),
            Err(error) => return Err(error),
        };
        let attempt = || {
            locked(&file, false, |file| {
                let header = Header::read(file)?;
                let state = header.read_state(file)?;
                Ok((header, state))
            })
        };
        let (header, state) = if wait {
            protocol::retry_lock(attempt)
        } else {
            attempt()
        }?;
        Ok((
            Self {
                file: Arc::new(Mutex::new(file)),
                header,
                can_submit,
            },
            state,
        ))
    }

    /// Whether this connection opened the endpoint with write access.
    pub fn can_submit(&self) -> bool {
        self.can_submit
    }

    /// Read the current complete revision. A busy lock returns `WouldBlock`.
    pub fn read(&self) -> Result<LiveState> {
        let file = self.try_handle()?;
        locked(&file, false, |file| {
            self.header.verify(file)?;
            self.header.read_state(file)
        })
    }

    /// Queue patches against `generation`, returning the request ID.
    /// Use [`Self::read`] to see the owner's receipt and resulting snapshot.
    /// A stale generation or an occupied request slot leaves the endpoint unchanged.
    pub fn submit(&self, generation: u64, patches: &[Patch]) -> Result<u64> {
        if !self.can_submit {
            return Err(
                io::Error::new(io::ErrorKind::PermissionDenied, "实时端点以只读方式打开").into(),
            );
        }
        let file = self.try_handle()?;
        locked(&file, true, |file| {
            self.header.verify(file)?;
            let current = self.header.read_state(file)?;
            if generation != current.generation {
                return Err(invalid("实时缓冲区版本已变化，请刷新后重试"));
            }
            validate_patches(patches, &current.writable)?;
            let request_id = next_request_id(&current)?;
            if self
                .header
                .read_request(file)?
                .is_some_and(|(pending, _)| pending == request_id)
            {
                return Err(invalid("有一项编辑正在等待主机处理"));
            }
            self.header
                .write_request(file, request_id, &encode_request(generation, patches))?;
            Ok(request_id)
        })
    }

    fn try_handle(&self) -> Result<MutexGuard<'_, File>> {
        match self.file.try_lock() {
            Ok(file) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(io::Error::from(io::ErrorKind::WouldBlock).into()),
            Err(TryLockError::Poisoned(_)) => Err(invalid("实时端点操作中断，请重新连接")),
        }
    }
}

/// The owner of a live buffer. This type uses only the snapshots passed to it and
/// validates edits against the ranges supplied at creation.
#[derive(Debug)]
pub struct LiveHost {
    file: File,
    header: Header,
    state: LiveState,
    outcome_uncertain: bool,
}

impl LiveHost {
    /// Pinned endpoint identity for matching a buffer to an explicitly linked debugger.
    pub fn endpoint_id(&self) -> [u8; 16] {
        self.header.id
    }

    /// Initialize a private local endpoint and move it into `path` without replacing a file.
    pub fn create(path: &Path, image: Snapshot, writable: Vec<LiveRange>) -> Result<Self> {
        check_endpoint_path(path)?;
        if image.len() > LIVE_MAX_BYTES {
            return Err(invalid("实时缓冲区不能超过 1 MiB"));
        }
        validate_ranges(image.base(), image.len(), &writable)?;
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let temp = tempfile::Builder::new()
            .prefix(".ce-debug-")
            .tempfile_in(directory)?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let nonce = checksum(temp.path().as_os_str().as_encoded_bytes());
        let id = timestamp ^ (u128::from(std::process::id()) << 96) ^ u128::from(nonce);
        let header = Header {
            id: id.to_le_bytes(),
            base: image.base(),
            len: image.len(),
            writable: writable.clone(),
        };
        let state = LiveState {
            snapshot: image,
            generation: 1,
            writable,
            receipt: None,
        };
        temp.as_file().set_len(header.file_len())?;
        header.write(temp.as_file())?;
        header.write_state(temp.as_file(), &state)?;
        temp.as_file().sync_all()?;
        let file = temp.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(Self {
            file,
            header,
            state,
            outcome_uncertain: false,
        })
    }

    /// Revoke the published ranges when a cooperating owner closes its session.
    /// Existing clients must reconnect and will then see a read-only snapshot.
    pub fn retire(&mut self) -> Result<()> {
        self.check_publishable()?;
        if self.header.writable.is_empty() {
            return Ok(());
        }
        let mut next = self.header.clone();
        next.writable.clear();
        locked(&self.file, true, |file| {
            self.header.verify(file)?;
            next.write(file)?;
            file.sync_data()?;
            Ok(())
        })?;
        self.header = next;
        self.state.writable.clear();
        Ok(())
    }

    /// The authoritative state owned by this host.
    pub fn state(&self) -> &LiveState {
        &self.state
    }

    /// Process one pending request if present, publishing an updated state and receipt.
    /// Call this from the application loop. With another client active the lock can return
    /// `WouldBlock`, and the caller can retry during its next iteration.
    pub fn poll(&mut self) -> Result<Option<LiveReceipt>> {
        self.check_publishable()?;
        let result = locked(&self.file, true, |file| {
            self.header.verify(file)?;
            let Some((request_id, data)) = self.header.read_request(file)? else {
                return Ok(None);
            };
            if request_id != next_request_id(&self.state)? {
                return Ok(None);
            }
            let edited = self.apply_request(&data)?;
            let accepted = edited.is_some();
            let mut state =
                self.new_state(edited.unwrap_or_else(|| self.state.snapshot.clone()))?;
            state.receipt = Some(LiveReceipt {
                request_id,
                accepted,
            });
            self.header.write_state(file, &state)?;
            Ok(Some(state))
        });
        let next = self.observe_commit(result)?;
        if let Some(state) = next {
            let receipt = state.receipt;
            self.state = state;
            return Ok(receipt);
        }
        Ok(None)
    }

    /// Publish a host-side update with the same base and length. Pending edits against a
    /// previous generation are rejected when polled.
    pub fn publish(&mut self, image: Snapshot) -> Result<()> {
        self.check_publishable()?;
        if !self.state.snapshot.same_layout(&image) {
            return Err(invalid("实时缓冲区的基址和尺寸必须保持一致"));
        }
        let next = self.new_state(image)?;
        let result = locked(&self.file, true, |file| {
            self.header.verify(file)?;
            self.header.write_state(file, &next)
        });
        self.observe_commit(result)?;
        self.state = next;
        Ok(())
    }

    fn observe_commit<T>(&mut self, result: Result<T>) -> Result<T> {
        if result.as_ref().is_err_and(is_unknown_commit) {
            self.outcome_uncertain = true;
        }
        result
    }

    fn check_publishable(&self) -> Result<()> {
        if self.outcome_uncertain {
            return Err(invalid("此次端点的最后一次发布结果未知，请创建新的端点"));
        }
        Ok(())
    }

    fn new_state(&self, snapshot: Snapshot) -> Result<LiveState> {
        Ok(LiveState {
            snapshot,
            generation: self
                .state
                .generation
                .checked_add(1)
                .ok_or_else(|| invalid("实时缓冲区的版本号已耗尽"))?,
            writable: self.state.writable.clone(),
            receipt: self.state.receipt,
        })
    }

    fn apply_request(&self, data: &[u8]) -> Result<Option<Snapshot>> {
        let Some((generation, patches)) = decode_request(data) else {
            return Ok(None);
        };
        if generation != self.state.generation
            || validate_patches(&patches, &self.state.writable).is_err()
        {
            return Ok(None);
        }
        let snapshot = &self.state.snapshot;
        let mut bytes = snapshot.bytes().to_vec();
        for patch in patches {
            let start = snapshot.offset(patch.address)?;
            bytes[start..start + patch.bytes.len()].copy_from_slice(&patch.bytes);
        }
        Ok(Some(Snapshot::new(snapshot.base(), bytes)?))
    }
}

fn next_request_id(state: &LiveState) -> Result<u64> {
    state
        .receipt
        .map_or(0, |receipt| receipt.request_id)
        .checked_add(1)
        .ok_or_else(|| invalid("实时缓冲区的请求编号已耗尽"))
}

fn last_byte(address: u64, len: usize) -> Option<u64> {
    address.checked_add(u64::try_from(len.checked_sub(1)?).ok()?)
}

fn validate_ranges(base: u64, len: usize, ranges: &[LiveRange]) -> Result<()> {
    if ranges.len() > MAX_RANGES {
        return Err(invalid("实时缓冲区最多允许 128 个可写范围"));
    }
    let last = last_byte(base, len).ok_or_else(|| invalid("实时缓冲区的地址范围无效"))?;
    let mut intervals = Vec::with_capacity(ranges.len());
    for range in ranges {
        let end =
            last_byte(range.address, range.len).ok_or_else(|| invalid("实时可写范围的尺寸无效"))?;
        if range.address < base || end > last {
            return Err(invalid("实时可写范围超出缓冲区"));
        }
        intervals.push((range.address, end));
    }
    validate_disjoint(&mut intervals)
}

fn validate_patches(patches: &[Patch], writable: &[LiveRange]) -> Result<()> {
    if !(1..=MAX_PATCHES).contains(&patches.len()) {
        return Err(invalid("每项实时编辑需要 1 到 1024 个补丁"));
    }
    let mut intervals = Vec::with_capacity(patches.len());
    for patch in patches {
        let end = last_byte(patch.address, patch.bytes.len())
            .ok_or_else(|| invalid("实时补丁的尺寸无效"))?;
        if !writable.iter().any(|range| {
            range.address <= patch.address
                && last_byte(range.address, range.len).is_some_and(|last| end <= last)
        }) {
            return Err(invalid(format!(
                "地址 {:X} 的实时补丁超出主机批准的范围",
                patch.address
            )));
        }
        intervals.push((patch.address, end));
    }
    validate_disjoint(&mut intervals)
}

fn validate_disjoint(intervals: &mut [(u64, u64)]) -> Result<()> {
    intervals.sort_unstable();
    if intervals.windows(2).any(|pair| pair[0].1 >= pair[1].0) {
        return Err(invalid("实时文件中的字节范围相互重叠"));
    }
    Ok(())
}

fn encode_request(generation: u64, patches: &[Patch]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&generation.to_le_bytes());
    bytes.extend_from_slice(&(patches.len() as u32).to_le_bytes());
    for patch in patches {
        bytes.extend_from_slice(&patch.address.to_le_bytes());
        bytes.extend_from_slice(&(patch.bytes.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&patch.bytes);
    }
    bytes
}

fn decode_request(mut bytes: &[u8]) -> Option<(u64, Vec<Patch>)> {
    let generation = u64::from_le_bytes(take(&mut bytes)?);
    let count = u32::from_le_bytes(take(&mut bytes)?) as usize;
    if !(1..=MAX_PATCHES).contains(&count) {
        return None;
    }
    let mut patches = Vec::with_capacity(count);
    for _ in 0..count {
        let address = u64::from_le_bytes(take(&mut bytes)?);
        let len = u32::from_le_bytes(take(&mut bytes)?) as usize;
        let (payload, rest) = bytes.split_at_checked(len)?;
        patches.push(Patch {
            address,
            bytes: payload.to_vec(),
        });
        bytes = rest;
    }
    bytes.is_empty().then_some((generation, patches))
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (part, rest) = bytes.split_first_chunk::<N>()?;
    *bytes = rest;
    Some(*part)
}

#[cfg(test)]
mod tests;
