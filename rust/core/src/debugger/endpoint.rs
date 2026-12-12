//! A small file protocol for user-selected local programs. The file handle and session
//! ID stay fixed after connect. Writes never encode an action beyond DebugCommand.
use super::{invalid, json_read, json_write, model::*, now_ms, retry_lock};
use crate::{
    Error, Result,
    live::protocol::{
        check_endpoint_path, locked, open_endpoint, read_at, read_record, write_at, write_record,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, TryLockError},
    time::{Duration, Instant},
};

const MAGIC: &[u8; 8] = b"CEDBG002";
const HEADER_SIZE: u64 = 24;
// The first 20 bytes of every slot are the commit tag, checksum, and payload size
// shared with the existing cooperative buffer format.
const RECORD_HEADER: u64 = 20;
const STATE_SIZE: usize = 512 * 1024;
const REQUEST_SIZE: usize = 8192;
const STATE_SLOT: u64 = RECORD_HEADER + STATE_SIZE as u64;
const REQUEST_START: u64 = HEADER_SIZE + 2 * STATE_SLOT;
const FILE_SIZE: u64 = REQUEST_START + RECORD_HEADER + REQUEST_SIZE as u64;

/// Number of directory entries inspected by one explicit discovery request.
pub const MAX_DIRECTORY_ENTRIES: usize = 2048;
const MAX_LISTED: usize = 128;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub revision: u64,
    pub expires_ms: u64,
    pub command: DebugCommand,
    session: [u8; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    id: [u8; 16],
}

impl Header {
    fn read(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        if metadata.len() != FILE_SIZE {
            return Err(invalid("调试端点长度无效"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
                return Err(invalid("调试端点必须是私有文件，且不得有额外的硬链接"));
            }
        }
        let mut header = [0; HEADER_SIZE as usize];
        read_at(file, 0, &mut header)?;
        if &header[..8] != MAGIC {
            return Err(invalid("无法识别调试端点版本"));
        }
        Ok(Self {
            id: header[8..].try_into().unwrap(),
        })
    }

    fn verify(&self, file: &File) -> Result<()> {
        if &Self::read(file)? != self {
            return Err(invalid("调试端点身份发生变化"));
        }
        Ok(())
    }

    fn write_state(&self, file: &File, generation: u64, state: &DebugState) -> Result<()> {
        let bytes = json_write(state)?;
        if bytes.len() > STATE_SIZE {
            return Err(invalid("观察数据超出调试端点容量"));
        }
        write_record(
            file,
            HEADER_SIZE + (generation % 2) * STATE_SLOT,
            generation,
            &bytes,
        )
    }

    fn read_state(&self, file: &File) -> Result<DebugState> {
        self.verify(file)?;
        let mut slots = [(0, HEADER_SIZE), (0, HEADER_SIZE + STATE_SLOT)];
        for (tag, start) in &mut slots {
            let mut bytes = [0; 8];
            read_at(file, *start, &mut bytes)?;
            *tag = u64::from_le_bytes(bytes);
        }
        slots.sort_by_key(|slot| std::cmp::Reverse(slot.0));
        for (tag, start) in slots {
            if tag == 0 {
                continue;
            }
            if let Some((_, bytes)) = read_record(file, start, STATE_SIZE)? {
                let state: DebugState = json_read(&bytes)?;
                state.validate()?;
                return Ok(state);
            }
        }
        Err(invalid("调试端点没有可读取的完整记录"))
    }

    fn pending(&self, file: &File, request_id: u64) -> Result<Option<Request>> {
        let Some((tag, bytes)) = read_record(file, REQUEST_START, REQUEST_SIZE)? else {
            return Ok(None);
        };
        if tag != request_id {
            return Ok(None);
        }
        // A corrupted or replaced request must not stall the publisher. Ignore it
        // and allow a fresh command for the same slot.
        let Ok(request) = serde_json::from_slice::<Request>(&bytes) else {
            return Ok(None);
        };
        Ok((request.session == self.id).then_some(request))
    }
}

pub(super) struct Publisher {
    file: File,
    header: Header,
    generation: u64,
}

impl Publisher {
    pub(super) fn create(path: &Path, state: &DebugState) -> Result<Self> {
        check_endpoint_path(path)?;
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let temp = tempfile::Builder::new()
            .prefix(".cedbg-")
            .rand_bytes(20)
            .tempfile_in(parent)?;
        // Random filename bytes only give an opaque, per-run identity. Access control
        // comes from private local file permissions and the publisher's policy.
        let filename = temp.path().file_name().unwrap().as_encoded_bytes();
        let header = Header {
            id: filename[filename.len() - 16..].try_into().unwrap(),
        };
        let file = temp.as_file();
        file.set_len(FILE_SIZE)?;
        write_at(file, 0, MAGIC)?;
        write_at(file, 8, &header.id)?;
        header.write_state(file, 1, state)?;
        file.sync_all()?;
        let file = temp.persist_noclobber(path).map_err(|e| e.error)?;
        header.verify(&file)?;
        Ok(Self {
            file,
            header,
            generation: 1,
        })
    }

    /// Only the publisher's in-memory state is authoritative.
    pub(super) fn flush(&mut self, state: &mut DebugState) -> Result<()> {
        retry_lock(|| {
            locked(&self.file, true, |file| {
                self.header.verify(file)?;
                Self::next(&self.header, &mut self.generation, file, state)
            })
        })
    }

    pub(super) fn poll(
        &mut self,
        state: &mut DebugState,
        heartbeat: bool,
        mut process: impl FnMut(&mut DebugState, Request) -> Result<()>,
    ) -> Result<()> {
        retry_lock(|| {
            locked(&self.file, true, |file| {
                self.header.verify(file)?;
                let request_id = state.next_request()?;
                let request = self.header.pending(file, request_id)?;
                let pending = request.is_some();
                if let Some(request) = request {
                    let rejection = process(state, request).err().map(|error| error.to_string());
                    if state.receipts.len() == MAX_RECEIPTS {
                        state.receipts.pop_front();
                    }
                    state.receipts.push_back(Receipt {
                        request: request_id,
                        rejection,
                    });
                }
                if heartbeat || pending {
                    Self::next(&self.header, &mut self.generation, file, state)?;
                }
                Ok(())
            })
        })
    }

    fn next(
        header: &Header,
        previous: &mut u64,
        file: &File,
        state: &mut DebugState,
    ) -> Result<()> {
        let generation = previous
            .checked_add(1)
            .ok_or_else(|| invalid("调试版本号已耗尽"))?;
        state.heartbeat_ms = now_ms();
        header.write_state(file, generation, state)?;
        *previous = generation;
        Ok(())
    }
}

/// A reader/controller for an explicitly selected, running debug publisher.
#[derive(Debug, Clone)]
pub struct DebugClient {
    file: Arc<Mutex<File>>,
    header: Header,
    writable: bool,
}

impl DebugClient {
    pub fn connect(path: &Path) -> Result<Self> {
        let (file, writable) = match open_endpoint(path, true) {
            Ok(file) => (file, true),
            Err(Error::Io(_)) => (open_endpoint(path, false)?, false),
            Err(other) => return Err(other),
        };
        let header = retry_lock(|| {
            locked(&file, false, |file| {
                let header = Header::read(file)?;
                header.read_state(file)?;
                Ok(header)
            })
        })?;
        Ok(Self {
            file: Arc::new(Mutex::new(file)),
            header,
            writable,
        })
    }

    pub fn writable(&self) -> bool {
        self.writable
    }

    fn with_file<T>(
        &self,
        exclusive: bool,
        mut operation: impl FnMut(&File) -> Result<T>,
    ) -> Result<T> {
        retry_lock(|| {
            let file = self.file.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => Error::Io(io::Error::from(ErrorKind::WouldBlock)),
                TryLockError::Poisoned(_) => invalid("调试连接异常，请重新连接"),
            })?;
            locked(&file, exclusive, |file| operation(file))
        })
    }

    /// Contains the last complete event history even after a clean shutdown.
    pub fn read(&self) -> Result<DebugState> {
        self.with_file(false, |file| self.header.read_state(file))
    }

    /// Queue one command against the control revision actually displayed by the client.
    pub fn submit(&self, revision: u64, command: DebugCommand) -> Result<u64> {
        self.submit_for(revision, command, Duration::from_millis(STALE_AFTER_MS))
    }

    fn submit_for(&self, revision: u64, command: DebugCommand, timeout: Duration) -> Result<u64> {
        if !self.writable {
            return Err(invalid("端点以只读方式打开"));
        }
        if let DebugCommand::Add { breakpoint } = &command {
            breakpoint.validate()?;
        }
        let request = Request {
            revision,
            expires_ms: now_ms()
                .saturating_add(timeout.as_millis().min(STALE_AFTER_MS.into()) as u64),
            command,
            session: self.header.id,
        };
        let bytes = json_write(&request)?;
        if bytes.len() > REQUEST_SIZE {
            return Err(invalid("调试命令超出长度限制"));
        }
        self.with_file(true, |file| {
            let state = self.header.read_state(file)?;
            if state.stale() {
                return Err(invalid("调试目标心跳超时，无法发送命令"));
            }
            if !state.can_request() {
                return Err(invalid("目标已结束或只允许观察"));
            }
            if state.control_revision != revision {
                return Err(invalid("调试状态已变化，请刷新后重试"));
            }
            let request_id = state.next_request()?;
            if self.header.pending(file, request_id)?.is_some() {
                return Err(invalid("其他调试请求正在等待目标响应"));
            }
            write_record(file, REQUEST_START, request_id, &bytes)?;
            Ok(request_id)
        })
    }

    /// Wait only for this request's receipt. A timeout never resubmits a command.
    pub fn command(
        &self,
        revision: u64,
        command: DebugCommand,
        timeout: Duration,
    ) -> Result<DebugState> {
        let request = self.submit_for(revision, command, timeout)?;
        let started = Instant::now();
        loop {
            let state = self.read()?;
            if let Some(receipt) = state
                .receipts
                .iter()
                .find(|receipt| receipt.request == request)
            {
                if let Some(reason) = &receipt.rejection {
                    return Err(invalid(format!("目标拒绝请求 {request}，{reason}")));
                }
                return Ok(state);
            }
            if state
                .receipts
                .back()
                .is_some_and(|receipt| receipt.request > request)
                || started.elapsed() >= timeout
                || state.phase == Phase::Finished
                || state.stale()
            {
                return Err(invalid(format!(
                    "无法确认请求 {request} 的执行结果，请重新读取目标状态"
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Show only endpoints in a directory the user explicitly chooses.
#[derive(Clone, Debug)]
pub struct TargetInfo {
    pub path: PathBuf,
    pub name: String,
    pub phase: Phase,
    pub allow_control: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TargetList {
    pub targets: Vec<TargetInfo>,
    pub truncated: bool,
    pub skipped: usize,
}

/// Non-recursive discovery. Ignore inaccessible, malformed, ended or stale publishers.
pub fn list_targets(directory: &Path) -> Result<TargetList> {
    check_endpoint_path(directory)?;
    let mut list = TargetList::default();
    for (index, item) in fs::read_dir(directory)?.enumerate() {
        if index >= MAX_DIRECTORY_ENTRIES || list.targets.len() >= MAX_LISTED {
            list.truncated = true;
            break;
        }
        let entry = match item {
            Ok(entry) => entry,
            Err(_) => {
                list.skipped += 1;
                continue;
            }
        };
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cedbg"))
        {
            continue;
        }
        // Never wait on a busy endpoint during discovery.
        let state = open_endpoint(&path, false)
            .and_then(|file| locked(&file, false, |f| Header::read(f)?.read_state(f)));
        match state {
            Ok(state) if state.phase != Phase::Finished && !state.stale() => {
                list.targets.push(TargetInfo {
                    path,
                    name: state.trace.target,
                    phase: state.phase,
                    allow_control: state.allow_control,
                });
            }
            _ => list.skipped += 1,
        }
    }
    list.targets
        .sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    Ok(list)
}

/// The optional live buffer is always a sibling of the publisher, never a path
/// read from an untrusted message.
pub fn linked_buffer_path(endpoint: &Path) -> PathBuf {
    let mut name = endpoint.as_os_str().to_os_string();
    name.push(".ce-debug");
    name.into()
}
