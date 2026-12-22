//! The GPUI side of a write-behind store: runs a [`persist::Queue`] on the
//! background executor, keeps one write running at a time, and hands the
//! result back to the store that owns it.

use std::sync::Arc;

use gpui_kit::Task;
use gpui_kit::prelude::*;
use persist::Queue;

/// Performs one queued write; an error is shown to the user.
type Perform<O> = Arc<dyn Fn(&O) -> Result<(), String> + Send + Sync>;

/// A store's background writer: the queue, how to perform one operation, and
/// the task of the write currently running.
pub(crate) struct WriteDriver<O> {
    /// Queued operations; shared with the background task.
    pub(crate) queue: Arc<Queue<O>>,
    /// Performs one queued operation off the UI thread.
    pub(crate) perform: Perform<O>,
    /// The running background write, if one is in flight.
    pub(crate) task: Option<Task<()>>,
}

impl<O: Send + 'static> WriteDriver<O> {
    /// A driver whose queue drops older pending operations that `superseded_by`
    /// says write the same file as a newer one.
    pub(crate) fn new(
        superseded_by: fn(&O, &O) -> bool,
        perform: impl Fn(&O) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            queue: Arc::new(Queue::new(superseded_by)),
            perform: Arc::new(perform),
            task: None,
        }
    }

    /// Queues `op`; call [`BackgroundWrite::write_soon`] afterwards.
    pub(crate) fn queue(&self, op: O) {
        self.queue.queue(op);
    }

    /// Writes everything queued now, on this thread, for the app closing.
    pub(crate) fn flush_blocking(&mut self) -> Result<(), String> {
        self.task = None;
        self.queue.write_pending(&*self.perform)
    }
}

/// A store that writes through a [`WriteDriver`] on the background executor.
pub(crate) trait BackgroundWrite<O: Send + 'static>: Sized + 'static {
    /// The store's writer.
    fn driver(&mut self) -> &mut WriteDriver<O>;

    /// Takes the result of a finished background write: remembers the error,
    /// if any, and notifies.
    fn on_write_finished(&mut self, result: Result<(), String>, cx: &mut Context<Self>);

    /// Whether a successful write should immediately pick up anything queued
    /// while it ran.
    fn wants_continue(&self) -> bool {
        true
    }

    /// Starts a background write unless one is already running; it writes
    /// whatever is latest when it takes the lock, and one more starts if
    /// something changed meanwhile.
    fn write_soon(&mut self, cx: &mut Context<Self>) {
        if self.driver().task.is_some() {
            return;
        }
        let driver = self.driver();
        let queue = Arc::clone(&driver.queue);
        let perform = Arc::clone(&driver.perform);
        let write = cx.background_spawn(async move { queue.write_pending(&*perform) });
        driver.task = Some(cx.spawn(async move |this, cx| {
            let result = write.await;
            this.update(cx, |this, cx| {
                this.driver().task = None;
                let failed = result.is_err();
                this.on_write_finished(result, cx);
                // After a failure the change waits for the next one: retrying
                // at once would spin on a folder that can't be written.
                if !failed && this.wants_continue() && !this.driver().queue.is_empty() {
                    this.write_soon(cx);
                }
            })
            .ok();
        }));
    }
}
