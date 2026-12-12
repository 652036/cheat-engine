use super::{FileEvent, file_label};
use crate::{Studio, Tab, egui, invalid};
use ce_core::{Editor, Error, LiveClient, LiveState, Patch, Result};
use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};

const ACK_WAIT: Duration = Duration::from_secs(8);

enum LiveWrite {
    Sending(Receiver<Result<u64>>),
    Waiting {
        request_id: u64,
        warn_at: Option<Instant>,
    },
}

pub(crate) struct LiveSession {
    client: LiveClient,
    state: LiveState,
    name: PathBuf,
    next_poll: Instant,
    receiver: Option<Receiver<Result<LiveState>>>,
    pending: Option<LiveWrite>,
    readable: bool,
}

impl LiveSession {
    pub(crate) fn can_submit(&self) -> bool {
        self.readable && self.pending.is_none() && !self.read_only()
    }

    pub(crate) fn read_only(&self) -> bool {
        !self.client.can_submit() || self.state.writable.is_empty()
    }

    pub(crate) fn can_write_range(&self, address: u64, len: usize) -> bool {
        len > 0
            && address.checked_add(len as u64 - 1).is_some_and(|last| {
                self.state.writable.iter().any(|range| {
                    range.len > 0
                        && address >= range.address
                        && range
                            .address
                            .checked_add(range.len as u64 - 1)
                            .is_some_and(|end| last <= end)
                })
            })
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state.generation
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn name(&self) -> &Path {
        &self.name
    }

    pub(crate) fn ready(&self) -> bool {
        self.readable
    }

    pub(crate) fn write_ranges(&self) -> usize {
        self.state.writable.len()
    }

    fn refresh(&mut self) {
        self.next_poll = Instant::now();
    }
}

impl Studio {
    pub(crate) fn connect_live(&mut self, path: PathBuf) {
        self.connect_live_checked(path, None);
    }

    pub(crate) fn connect_live_checked(&mut self, path: PathBuf, expected: Option<[u8; 16]>) {
        let interval = Duration::from_millis(self.settings.refresh_ms);
        self.file_worker("正在连接协作缓冲区", move || {
            let (client, state) = LiveClient::connect_snapshot(&path)?;
            if expected.is_some_and(|id| id != client.endpoint_id()) {
                return Err(invalid("缓冲区已被替换，请重新选择调试目标。"));
            }
            Ok(FileEvent::Live(Box::new(LiveSession {
                client,
                state,
                name: path,
                next_poll: Instant::now() + interval,
                receiver: None,
                pending: None,
                readable: true,
            })))
        });
    }

    pub(crate) fn disconnect_live(&mut self) {
        if let Some(session) = self.live.take() {
            let path = file_label(session.name());
            self.origin_label = Some(format!("{path} · 离线副本"));
            self.target_changed(crate::TargetChange::SameLayout);
            self.notice(format!("已断开 {path}，保留最后一份快照。"));
        }
    }

    pub(crate) fn replace_with_live(&mut self, session: LiveSession) {
        self.replace_target(session.state.snapshot.clone(), None, false);
        let status = if session.read_only() {
            "已以只读方式连接协作缓冲区。".to_owned()
        } else {
            format!("协作缓冲区已连接 · {} 个可写区间", session.write_ranges())
        };
        self.live = Some(session);
        self.tab = Tab::Scan;
        self.notice(status);
    }

    pub(crate) fn submit_live(&mut self, patches: &[Patch]) -> Result<bool> {
        let session = self
            .live
            .as_mut()
            .ok_or_else(|| invalid("请先连接协作缓冲区。"))?;
        if patches.is_empty() {
            return Ok(false);
        }
        if patches
            .iter()
            .any(|patch| !session.can_write_range(patch.address, patch.bytes.len()))
        {
            return Err(invalid("编辑范围超出目标程序允许的可写区间。"));
        }
        let client = session.client.clone();
        let generation = session.state.generation;
        let patches = patches.to_vec();
        let (sender, receiver) = channel();
        thread::Builder::new()
            .name("cooperative-write".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_millis(300);
                let result = loop {
                    match client.submit(generation, &patches) {
                        Err(Error::Io(error))
                            if error.kind() == io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(18))
                        }
                        result => break result,
                    }
                };
                let _ = sender.send(result);
            })?;
        session.pending = Some(LiveWrite::Sending(receiver));
        self.notice("正在提交协作写入请求。");
        Ok(true)
    }

    pub(crate) fn poll_live(&mut self, ctx: &egui::Context) {
        let Some(session) = self.live.as_mut() else {
            return;
        };
        let now = Instant::now();
        let mut status = match session.pending.as_mut() {
            Some(LiveWrite::Sending(receiver)) => match receiver.try_recv() {
                Ok(Ok(request_id)) => {
                    session.pending = Some(LiveWrite::Waiting {
                        request_id,
                        warn_at: Some(now + ACK_WAIT),
                    });
                    session.refresh();
                    Some(Ok("写入请求已提交，等待目标程序确认。".to_owned()))
                }
                Ok(Err(error)) => {
                    session.pending = None;
                    session.refresh();
                    Some(Err(format!("无法提交协作写入 · {error}")))
                }
                Err(TryRecvError::Disconnected) => {
                    session.pending = None;
                    session.refresh();
                    Some(Err("协作写入未返回处理结果。".to_owned()))
                }
                Err(TryRecvError::Empty) => None,
            },
            Some(LiveWrite::Waiting { warn_at, .. })
                if warn_at.is_some_and(|limit| now >= limit) =>
            {
                *warn_at = None;
                Some(Err(
                    "目标程序尚未确认写入。可继续等待或断开连接。".to_owned()
                ))
            }
            _ => None,
        };
        if let Some(receiver) = session.receiver.as_ref() {
            match receiver.try_recv() {
                Ok(result) => {
                    session.receiver = None;
                    match result {
                        Ok(state) => {
                            if !state.snapshot.same_layout(&session.state.snapshot) {
                                let session = self.live.take().expect("live session is present");
                                self.origin_label =
                                    Some(format!("{} · 离线副本", file_label(&session.name)));
                                self.target_changed(crate::TargetChange::SameLayout);
                                self.error(format!(
                                    "协作缓冲区的地址范围已变化。已保留最后一份快照，请重新连接 {}。",
                                    file_label(&session.name)
                                ));
                                return;
                            }
                            if state.generation != session.state.generation || !session.readable {
                                self.editor = Some(Editor::new(state.snapshot.clone()));
                            }
                            if let Some(LiveWrite::Waiting { request_id, .. }) = session.pending
                                && let Some(receipt) = &state.receipt
                                && receipt.request_id >= request_id
                            {
                                session.pending = None;
                                status = Some(if receipt.request_id > request_id {
                                    Err("读到较新的写入回执，无法确认原请求的结果。".to_owned())
                                } else if receipt.accepted {
                                    Ok("协作缓冲区已确认写入。".to_owned())
                                } else {
                                    Err("目标程序拒绝了写入请求。".to_owned())
                                });
                            }
                            session.state = state;
                            session.readable = true;
                        }
                        Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => {
                            if session.readable {
                                status = Some(Err(format!("协作缓冲区暂不可读 · {error}")));
                            }
                            session.readable = false;
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    session.receiver = None;
                    session.readable = false;
                    status = Some(Err("协作缓冲区读取已中断。".to_owned()));
                }
            }
        }
        if session.receiver.is_none() && now >= session.next_poll {
            let client = session.client.clone();
            let (sender, receiver) = channel();
            match thread::Builder::new()
                .name("cooperative-read".into())
                .spawn(move || {
                    let _ = sender.send(client.read());
                }) {
                Ok(_) => session.receiver = Some(receiver),
                Err(error) => {
                    session.readable = false;
                    status = Some(Err(format!("无法更新协作缓冲区 · {error}")));
                }
            }
            session.next_poll = now + Duration::from_millis(self.settings.refresh_ms);
        }
        if session.receiver.is_some() || matches!(session.pending, Some(LiveWrite::Sending(_))) {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else {
            ctx.request_repaint_after(session.next_poll.saturating_duration_since(now));
        }
        match status {
            Some(Ok(notice)) => self.notice(notice),
            Some(Err(error)) => self.error(error),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::Snapshot;
    #[test]
    fn cooperative_edit_changes_the_snapshot_only_after_the_host_acknowledges() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("live.cebuf");
        let mut host = ce_core::LiveHost::create(
            &path,
            Snapshot::new(0x40, vec![1, 2, 3])?,
            vec![ce_core::LiveRange {
                address: 0x41,
                len: 1,
            }],
        )?;
        let mut studio = Studio::default();
        let ctx = egui::Context::default();
        studio.connect_live(path);
        let deadline = Instant::now() + Duration::from_secs(3);
        while studio.file_job.is_some() {
            studio.poll_file_job();
            assert!(Instant::now() < deadline, "connection was never returned");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(studio.can_write_range(0x41, 1));
        assert!(!studio.can_write_range(0x40, 1));
        assert!(!studio.can_write_range(0x41, 2));
        assert!(studio.apply_patches(vec![Patch {
            address: 0x41,
            bytes: vec![42],
        }])?);
        assert!(!studio.can_write_range(0x41, 1));
        assert_eq!(studio.snapshot().unwrap().read(0x41, 1)?, &[2]);

        while studio.live.as_ref().is_some_and(LiveSession::pending) {
            studio.poll_live(&ctx);
            match host.poll() {
                Ok(_) => {}
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
            assert!(
                Instant::now() < deadline,
                "host acknowledgement was never returned"
            );
            thread::sleep(Duration::from_millis(8));
        }
        assert_eq!(studio.snapshot().unwrap().read(0x41, 1)?, &[42]);
        assert!(studio.can_write_range(0x41, 1));
        assert!(!studio.snapshot_dirty());
        Ok(())
    }
}
