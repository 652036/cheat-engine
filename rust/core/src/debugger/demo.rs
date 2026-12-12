//! A real opt-in program shared by the standalone command and the desktop's
//! in-process example. The source checkpoints surround actual game-state updates.
mod game;

use super::{
    Checkpoint, DebugClient, DebugHost, Frame, HostOptions, Phase, Trace, Variable, invalid,
    linked_buffer_path, retry_lock,
};
use crate::{Demo, Editor, LiveHost, LiveRange, Patch, Result};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct DemoTarget {
    debug: DebugHost,
    data: LiveHost,
    turn: u64,
}

impl DemoTarget {
    pub fn options() -> HostOptions {
        HostOptions {
            pause_on_entry: true,
            interval_ms: Some(400),
            ..HostOptions::new("生命值练习")
        }
    }

    /// Publish the source view and a distinct, identity-linked data endpoint.
    /// Only the four bytes of the health field are writable. Observe-only mode
    /// additionally disables all writes to that field.
    pub fn start(path: &Path, options: HostOptions) -> Result<Self> {
        crate::live::protocol::check_endpoint_path(path)?;
        match path.symlink_metadata() {
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "调试端点已存在",
                )
                .into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        options.validate()?;
        let writable = if options.allow_control {
            vec![LiveRange {
                address: Demo::HEALTH,
                len: 4,
            }]
        } else {
            vec![]
        };
        let mut data = LiveHost::create(
            &linked_buffer_path(path),
            Demo::new()?.initial().clone(),
            writable,
        )?;
        let debug = match DebugHost::publish(path, options, Some(&data)) {
            Ok(debug) => debug,
            Err(error) => {
                // Revoke edits on a sidecar if the other endpoint raced us.
                let _ = retry_lock(|| data.retire());
                return Err(error);
            }
        };
        let mut target = Self {
            debug,
            data,
            turn: 1,
        };
        target.begin_turn()?;
        Ok(target)
    }

    pub fn state(&self) -> &super::DebugState {
        self.debug.state()
    }

    fn set_health(&mut self, next: u32) -> Result<()> {
        let mut editor = Editor::new(self.data.state().snapshot.clone());
        editor.apply(vec![Patch {
            address: Demo::HEALTH,
            bytes: next.to_le_bytes().to_vec(),
        }])?;
        retry_lock(|| self.data.publish(editor.image().clone()))
    }

    fn health(&self) -> Result<u32> {
        let bytes = self.data.state().snapshot.read(Demo::HEALTH, 4)?;
        Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn variables(&self) -> Result<Vec<Variable>> {
        let health = self.health()?;
        Ok(vec![
            Variable {
                name: "health".into(),
                value: health.into(),
            },
            Variable {
                name: "turn".into(),
                value: self.turn.into(),
            },
            Variable {
                name: "low".into(),
                value: (health <= 27).into(),
            },
        ])
    }

    fn wait_for_run(&mut self, running: &impl Fn() -> bool) -> Result<bool> {
        let start = Instant::now();
        while running() {
            if let Some(receipt) = retry_lock(|| self.data.poll())?
                && receipt.accepted
                && self.debug.state().phase == Phase::Paused
            {
                self.debug.refresh_variables(self.variables()?)?;
            }
            let phase = self.debug.poll()?;
            let interval = self.debug.state().interval_ms.unwrap_or(0);
            if phase == Phase::Running && start.elapsed() >= Duration::from_millis(interval) {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(8));
        }
        Ok(false)
    }
}

impl Drop for DemoTarget {
    fn drop(&mut self) {
        let _ = retry_lock(|| self.data.retire());
    }
}

/// Desktop-owned toy program. It never locates or launches another executable.
/// Dropping the value stops the worker, joins it and removes the temporary files.
pub struct LocalDemo {
    _directory: tempfile::TempDir,
    path: PathBuf,
    client: DebugClient,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl LocalDemo {
    pub fn start() -> Result<Self> {
        let directory = tempfile::Builder::new().prefix("ce-tutorial-").tempdir()?;
        let path = directory.path().join("training.cedbg");
        let program = DemoTarget::start(&path, DemoTarget::options())?;
        let client = DebugClient::connect(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let worker = thread::Builder::new()
            .name("ce-debug-demo".into())
            .spawn(move || program.run(&signal, None))?;
        Ok(Self {
            _directory: directory,
            path,
            client,
            stop,
            worker: Some(worker),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn finished(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(|worker| worker.is_finished())
    }

    pub fn stop(mut self) -> Result<()> {
        self.join()
    }

    /// Stop the worker before taking the last recording, including events that
    /// happened since the desktop's most recent refresh.
    pub fn finish_recording(mut self) -> Result<Trace> {
        self.join()?;
        let last = self.client.read()?;
        if last.phase != Phase::Finished {
            return Err(invalid("未能读取示例的最终状态"));
        }
        Ok(last.trace)
    }

    fn join(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            self.stop.store(true, Ordering::Relaxed);
            worker.join().map_err(|_| invalid("练习目标异常结束"))??;
        }
        Ok(())
    }
}

impl Drop for LocalDemo {
    fn drop(&mut self) {
        let _ = self.join();
    }
}
