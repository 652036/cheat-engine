use super::{invalid, json_read, json_write, model::*};
use crate::{Result, memory::open_regular, save_bytes};
use std::{io::Read, path::Path};

const MAGIC: &[u8; 8] = b"CETRCE01";
const HEADER_SIZE: usize = 16;
const FILE_LIMIT: usize = MAX_HISTORY_BYTES + 4096;

impl Trace {
    /// Returns whether this is a tail of a longer recording.
    pub fn truncated(&self) -> bool {
        self.events.front().is_some_and(|event| event.sequence > 1)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_text(&self.target, 160)?;
        if self.events.len() > MAX_EVENTS {
            return Err(invalid("调试轨迹的事件数量超过限制"));
        }
        let mut previous: Option<&TraceEvent> = None;
        let mut total = 0;
        for event in &self.events {
            if event.sequence == 0
                || previous.is_some_and(|prior| {
                    prior.sequence.checked_add(1) != Some(event.sequence)
                        || prior.elapsed_ms > event.elapsed_ms
                })
                || matches!(event.reason, Reason::Breakpoint { id: 0 })
            {
                return Err(invalid("调试轨迹的事件编号或时间无效"));
            }
            event.point.validate()?;
            let bytes = json_write(event)?.len();
            total += bytes;
            if bytes > MAX_EVENT_BYTES || total > MAX_HISTORY_BYTES {
                return Err(invalid("调试轨迹超出数据上限"));
            }
            previous = Some(event);
        }
        Ok(())
    }

    /// Store data events only, without endpoint identity, paths or active control commands.
    pub fn save(&self, path: &Path, overwrite: bool) -> Result<()> {
        self.validate()?;
        if self.events.is_empty() {
            return Err(invalid("没有可保存的调试事件"));
        }
        let payload = json_write(self)?;
        if payload.len() > FILE_LIMIT {
            return Err(invalid("调试轨迹文件太大"));
        }
        let mut bytes = Vec::with_capacity(HEADER_SIZE + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
        bytes.extend(payload);
        save_bytes(path, &bytes, overwrite)
    }

    /// Parse a bounded, read-only recording without resolving any source file names.
    pub fn load(path: &Path) -> Result<Self> {
        let mut file = open_regular(path)?;
        let mut header = [0; HEADER_SIZE];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(invalid("无法识别调试轨迹版本"));
        }
        let len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(header[12..16].try_into().unwrap());
        if len > FILE_LIMIT || file.metadata()?.len() != (HEADER_SIZE + len) as u64 {
            return Err(invalid("调试轨迹长度无效"));
        }
        let mut payload = vec![0; len];
        file.read_exact(&mut payload)?;
        if file.read(&mut [0])? != 0 || crc32fast::hash(&payload) != checksum {
            return Err(invalid("调试轨迹校验失败"));
        }
        let trace: Self = json_read(&payload)?;
        trace.validate()?;
        if trace.events.is_empty() {
            return Err(invalid("调试轨迹不包含事件"));
        }
        Ok(trace)
    }
}
