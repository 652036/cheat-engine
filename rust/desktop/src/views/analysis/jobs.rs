//! One bounded, cancellable-by-discard worker slot per independent inspection operation.

use ce_core::{Error, Result};
use eframe::egui;
use std::{sync::mpsc, thread, time::Duration};

pub(in crate::views) struct Job<T>(Option<mpsc::Receiver<Result<T>>>);

impl<T> Default for Job<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Send + 'static> Job<T> {
    pub(in crate::views) fn running(&self) -> bool {
        self.0.is_some()
    }

    pub(in crate::views) fn start(
        &mut self,
        name: &str,
        run: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<()> {
        if self.running() {
            return Err(Error::Invalid("请等待本次后台处理完成".into()));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _ = tx.send(run());
            })?;
        self.0 = Some(rx);
        Ok(())
    }

    pub(in crate::views) fn poll(&mut self, ctx: &egui::Context) -> Option<Result<T>> {
        let result = match self.0.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(40));
                return None;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(Error::Invalid("后台处理意外结束".into())),
        };
        self.0 = None;
        Some(result)
    }
}
