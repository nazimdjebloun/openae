//! The session database, off the UI thread.
//!
//! Everything chats store and read goes through one queue, worked off by one
//! thread in the order it came in: a turn is stored before the messages in
//! it, and what is read contains everything stored before it. The window
//! never waits for the disk, not even while another openAE holds the
//! database.
//!
//! So what a chat shows is changed first, in memory, and stored after that.
//! Rows that others refer to get their id from [`Database::new_id`], which
//! doesn't need the disk either.

use std::panic::{AssertUnwindSafe, catch_unwind};

use sessions::SessionError;

use super::*;

/// One thing to do with the database.
type Job = Box<dyn FnOnce(&SessionStore) + Send>;

/// The queue in front of the session database. Its clones share it.
#[derive(Clone)]
pub struct Database {
    store: SessionStore,
    /// Where jobs go; none to do each right away.
    jobs: Option<crossbeam_channel::Sender<Job>>,
}

impl Database {
    /// Puts a queue in front of `store`. Headless tests do without its
    /// thread, so that what they did is stored when they look.
    pub fn new(store: SessionStore) -> Self {
        if cfg!(test) {
            Self::immediate(store)
        } else {
            Self::queued(store)
        }
    }

    /// Does everything right away, for a database that is only in memory.
    pub(super) fn immediate(store: SessionStore) -> Self {
        Self { store, jobs: None }
    }

    pub(super) fn queued(store: SessionStore) -> Self {
        let (jobs, queue) = crossbeam_channel::unbounded::<Job>();
        let worker = store.clone();
        let started = std::thread::Builder::new()
            .name("chat database".to_owned())
            .spawn(move || {
                // Ends with the last clone, after what was still queued.
                for job in queue {
                    // One job going wrong must not keep the rest from being
                    // stored. The panic itself is in the log.
                    let _ = catch_unwind(AssertUnwindSafe(|| job(&worker)));
                }
            });
        Self {
            store,
            jobs: started
                .log_err("chat", "start the database thread")
                .map(|_| jobs),
        }
    }

    fn enqueue(&self, job: Job) {
        match &self.jobs {
            // The thread only ends once nobody can send.
            Some(jobs) => drop(jobs.send(job)),
            None => job(&self.store),
        }
    }

    /// Stores something. A failure is logged as being unable to do `what`.
    pub(crate) fn write<T>(
        &self,
        what: &'static str,
        job: impl FnOnce(&SessionStore) -> Result<T, SessionError> + Send + 'static,
    ) {
        self.enqueue(Box::new(move |store| {
            job(store).log_err("chat", what);
        }));
    }

    /// Asks the database something. The answer arrives in the channel.
    pub(crate) fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&SessionStore) -> T + Send + 'static,
    ) -> smol::channel::Receiver<T> {
        let (tx, rx) = smol::channel::bounded(1);
        self.enqueue(Box::new(move |store| {
            let _ = tx.try_send(job(store));
        }));
        rx
    }

    /// An id for a turn, a message or a handoff that is yet to be stored.
    pub(super) fn new_id(&self) -> i64 {
        self.store.new_id()
    }

    /// Waits until everything asked for so far is done: openAE is closing.
    pub fn finish(&self) {
        let _ = self.ask(|_| ()).recv_blocking();
    }

    /// The database itself, past the queue: to read a project's chats before
    /// there is anything to show, and for tests.
    pub(crate) fn direct(&self) -> &SessionStore {
        &self.store
    }
}

impl ChatStore {
    /// Everything said in a conversation so far, for its agent to read.
    pub(crate) fn said_so_far(
        &self,
        conversation_id: &str,
    ) -> smol::channel::Receiver<Result<Vec<CanonicalMessage>, SessionError>> {
        let id = conversation_id.to_owned();
        self.db.ask(move |db| db.messages(&id, None))
    }

    /// Does something with the database, then `done` back here with what
    /// came of it.
    pub(super) fn with_database<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&SessionStore) -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.db.jobs.is_none() {
            let answer = job(&self.db.store);
            return done(self, answer, cx);
        }
        let answer = self.db.ask(job);
        cx.spawn(async move |this, cx| {
            if let Ok(answer) = answer.recv().await {
                this.update(cx, |this, cx| done(this, answer, cx)).ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_run_in_order_and_one_going_wrong_stops_none() {
        let db = Database::queued(SessionStore::open_in_memory().expect("open"));
        let done = Arc::new(parking_lot::Mutex::new(Vec::new()));
        for number in 0..100 {
            let done = done.clone();
            db.write("count", move |_| {
                assert_ne!(number, 50, "this one goes wrong");
                done.lock().push(number);
                Ok(())
            });
        }
        let so_far = done.clone();
        let read = db.ask(move |_| so_far.lock().len());
        assert_eq!(read.recv_blocking(), Ok(99));
        db.finish();
        assert!(done.lock().is_sorted());
    }
}
