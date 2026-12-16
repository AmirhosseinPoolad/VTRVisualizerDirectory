//! Run slow work (file dialogs, parsing, routing) off the UI thread so the
//! window never stops responding.

use eframe::egui;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

/// A value being computed on a background thread.
pub struct Task<T> {
    rx: Receiver<T>,
}

impl<T: Send + 'static> Task<T> {
    /// Run `f` on a new thread and repaint the UI when it finishes.
    pub fn spawn(ctx: &egui::Context, f: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
        Self { rx }
    }

    /// The result, once ready. `Some(Err)` if the thread panicked.
    pub fn poll(&self) -> Option<Result<T, String>> {
        match self.rx.try_recv() {
            Ok(v) => Some(Ok(v)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("background task crashed".into())),
        }
    }

    /// Like [`poll`](Self::poll), but waits up to `timeout` first. Lets
    /// quick jobs finish within the same frame without flashing a spinner.
    #[allow(dead_code)]
    pub fn wait(&self, timeout: Duration) -> Option<Result<T, String>> {
        match self.rx.recv_timeout(timeout) {
            Ok(v) => Some(Ok(v)),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Err("background task crashed".into())),
        }
    }
}

/// Minimal executor for the async file dialogs.
fn block_on<F: Future>(fut: F) -> F::Output {
    struct ThreadWaker(std::thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Show an "open file" dialog without blocking the UI.
pub fn pick_file(ctx: &egui::Context, dialog: rfd::AsyncFileDialog) -> Task<Option<PathBuf>> {
    Task::spawn(ctx, move || block_on(dialog.pick_file()).map(|h| h.path().to_path_buf()))
}

/// Show a "save file" dialog and write `contents` to the chosen file,
/// without blocking the UI. Yields a status message, or `None` if cancelled.
pub fn save_file(ctx: &egui::Context, dialog: rfd::AsyncFileDialog, contents: String) -> Task<Option<String>> {
    Task::spawn(ctx, move || {
        let path = block_on(dialog.save_file())?.path().to_path_buf();
        Some(match std::fs::write(&path, contents) {
            Ok(()) => format!("Wrote {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        })
    })
}
