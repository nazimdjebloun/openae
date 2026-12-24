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

use parking_lot::Mutex;
use sessions::{DraftRecord, SessionError};

use super::*;

/// One thing to do with the database.
type Job = Box<dyn FnOnce(&SessionStore) + Send>;

/// What a project's chats start with, read before its window needs it.
struct Ahead {
    project: ProjectId,
    lists: Option<Lists>,
    drafts: Option<Vec<DraftRecord>>,
    /// The conversations whose tabs are on show.
    shown: Vec<LiveSession>,
}

impl Ahead {
    fn read(store: &SessionStore, project: ProjectId, shown: &[String]) -> Self {
        Self {
            shown: shown
                .iter()
                .filter_map(|id| read_conversation(store, id))
                .collect(),
            lists: Lists::read(store, project.as_str()),
            drafts: store
                .drafts_for_project(project.as_str())
                .log_err("chat", "read the drafts"),
            project,
        }
    }
}

/// Reads the conversation `id` as its tab shows it; `None` when it is gone or
/// in the trash.
pub(super) fn read_conversation(db: &SessionStore, id: &str) -> Option<LiveSession> {
    let record = db
        .conversation(id)
        .log_err("chat", "read the conversation")
        .flatten()?;
    record
        .deleted_at
        .is_none()
        .then(|| staging::read_live(db, &record))
}

/// The queue in front of the session database. Its clones share it.
#[derive(Clone)]
pub struct Database {
    store: SessionStore,
    /// Where jobs go; none to do each right away.
    jobs: Option<crossbeam_channel::Sender<Job>>,
    /// The project read last with [`Database::read_ahead`].
    ahead: Arc<Mutex<Option<Ahead>>>,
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
        Self {
            store,
            jobs: None,
            ahead: Arc::default(),
        }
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
            ahead: Arc::default(),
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

    /// An id for a row that is yet to be stored, such as a message.
    pub(crate) fn new_id(&self) -> i64 {
        self.store.new_id()
    }

    /// Deletes what was given up, one piece after the other. What others ask
    /// for in between comes first, and what openAE closing cuts short goes on
    /// at the next start.
    pub(crate) fn clear_away(&self) {
        let queue = self.clone();
        self.write("delete what was given up", move |db| {
            if db.clear_away()? {
                queue.clear_away();
            }
            Ok(())
        });
    }

    /// Puts the database in order, some time after openAE has started. It
    /// looks through a folder first, so not from the UI thread.
    pub(crate) fn tidy(&self) {
        let old = host::pictures::kept_long_ago();
        self.write("delete unused pictures", move |db| {
            db.delete_unused_pictures(&old)
        });
        self.clear_away();
    }

    /// Waits until everything asked for so far is done: openAE is closing.
    pub fn finish(&self) {
        let _ = self.ask(|_| ()).recv_blocking();
    }

    /// Reads what `project` starts with, so that opening it doesn't
    /// wait for the disk: its lists, and the conversations `shown` in its
    /// tabs. The answer says it is there.
    pub(crate) fn read_ahead(
        &self,
        project: ProjectId,
        shown: Vec<String>,
    ) -> smol::channel::Receiver<()> {
        let ahead = self.ahead.clone();
        self.ask(move |store| *ahead.lock() = Some(Ahead::read(store, project, &shown)))
    }

    /// The conversation `id` of `project`, if it was read ahead.
    pub(super) fn first_shown(&self, project: &str, id: &str) -> Option<LiveSession> {
        self.take_ahead(project, |ahead| {
            let at = ahead
                .shown
                .iter()
                .position(|live| live.conversation_id == id)?;
            Some(ahead.shown.swap_remove(at))
        })
    }

    /// The chats of `project`: those read ahead, or else read now.
    pub(super) fn first_lists(&self, project: &str) -> Option<Lists> {
        self.take_ahead(project, |ahead| ahead.lists.take())
            .or_else(|| Lists::read(&self.store, project))
    }

    /// What was typed but not sent in `project`, likewise.
    pub(in crate::chat) fn first_drafts(&self, project: &str) -> Vec<DraftRecord> {
        self.take_ahead(project, |ahead| ahead.drafts.take())
            .or_else(|| {
                self.store
                    .drafts_for_project(project)
                    .log_err("chat", "read the drafts")
            })
            .unwrap_or_default()
    }

    /// The chats of every project that have something typed and not sent, each
    /// with its project.
    pub(in crate::chat) fn read_unsent(
        &self,
    ) -> smol::channel::Receiver<Option<Vec<(String, String)>>> {
        self.ask(|db| {
            db.chats_with_drafts()
                .log_err("chat", "read which projects have drafts")
        })
    }

    /// Drops what was read ahead and not used: it gets old.
    pub(crate) fn forget_ahead(&self) {
        *self.ahead.lock() = None;
    }

    fn take_ahead<T>(
        &self,
        project: &str,
        take: impl FnOnce(&mut Ahead) -> Option<T>,
    ) -> Option<T> {
        let mut ahead = self.ahead.lock();
        take(
            ahead
                .as_mut()
                .filter(|ahead| ahead.project.as_str() == project)?,
        )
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
        let done = Arc::new(Mutex::new(Vec::new()));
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
