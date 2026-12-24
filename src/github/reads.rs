//! How a tab's reads of GitHub go: which are out, since when, and what
//! happens when they fail.
//!
//! A tab reads in rounds. The reads of a round go out together and land one
//! by one. While a round is out, whoever wants another waits for it to end
//! ([`Lane::begin`]), so polls never pile up. Only the user can give one up
//! ([`Lane::give_up`]), once it has been out long enough to look stuck. A
//! round that failed for a reason that may pass is read again by itself.

use std::time::{Duration, SystemTime};

use forge::ForgeError;
use gpui_kit::{Context, Task};

/// Reads out this long are slow: the user is told, and may ask anew.
pub(crate) const SLOW: Duration = Duration::from_secs(5);

/// How soon a failed read is tried again, doubling up to [`PAUSE_MOST`].
const PAUSE_FIRST: Duration = Duration::from_secs(5);
const PAUSE_MOST: Duration = Duration::from_secs(60);
/// The longest wait for the request budget to refill at a time.
const REFILL_MOST: Duration = Duration::from_secs(15 * 60);

/// How long to wait before trying again, after `failures` in a row, the last
/// for `error`. A used-up request budget is waited out.
pub(crate) fn pause(error: &ForgeError, failures: u32) -> Duration {
    if let ForgeError::RateLimited { reset } = error {
        let refill = reset.and_then(|reset| reset.duration_since(SystemTime::now()).ok());
        return refill.unwrap_or_default().clamp(PAUSE_MOST, REFILL_MOST);
    }
    let doubled = PAUSE_FIRST * 2u32.saturating_pow(failures.clamp(1, 10) - 1);
    doubled.min(PAUSE_MOST)
}

/// One lane's reads.
#[derive(Default)]
pub(crate) struct Reads {
    /// Counts the rounds: what an earlier one still brings is dropped.
    round: u64,
    /// Reads of this round still out.
    out: usize,
    /// They have been out for longer than [`SLOW`].
    slow: bool,
    /// Asked for another round meanwhile.
    again: bool,
    /// A read of this round failed for a reason that may pass.
    failed: Option<ForgeError>,
    /// Rounds that did, in a row.
    failures: u32,
    clock: Option<Task<()>>,
    retry: Option<Task<()>>,
}

impl Reads {
    /// A round is out.
    pub(crate) fn going(&self) -> bool {
        self.out > 0
    }

    /// It has been out for long.
    pub(crate) fn slow(&self) -> bool {
        self.slow
    }

    /// Ends the round here and now, and forgets what was planned next.
    pub(crate) fn stop(&mut self) {
        *self = Self {
            round: self.round + 1,
            failures: self.failures,
            ..Self::default()
        };
    }
}

/// Where a view `V` keeps some [`Reads`], and what it does around them.
pub(crate) struct Lane<V: 'static> {
    pub(crate) reads: fn(&mut V) -> &mut Reads,
    /// Asks for another round.
    pub(crate) again: fn(&mut V, &mut Context<V>),
    /// A round has ended, and no other follows at once.
    pub(crate) done: fn(&mut V, &mut Context<V>),
}

impl<V> Clone for Lane<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Lane<V> {}

impl<V: 'static> Lane<V> {
    /// Starts a round, whose reads are to go out right after. `false` when
    /// one is out: another follows once it has ended.
    pub(crate) fn begin(self, this: &mut V, cx: &mut Context<V>) -> bool {
        let reads = (self.reads)(this);
        if reads.going() {
            reads.again = true;
            return false;
        }
        reads.stop();
        let round = reads.round;
        reads.clock = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            this.update(cx, |this, cx| {
                let reads = (self.reads)(this);
                if reads.round == round && reads.going() {
                    reads.slow = true;
                    cx.notify();
                }
            })
            .ok();
        }));
        true
    }

    /// Joins the round that is out, or starts one.
    pub(crate) fn join(self, this: &mut V, cx: &mut Context<V>) {
        if !(self.reads)(this).going() {
            self.begin(this, cx);
        }
    }

    /// Sends one read of the round out. `call` runs off the UI thread, and
    /// `land` takes its answer in unless the round was given up.
    pub(crate) fn read<T: Send + 'static>(
        self,
        this: &mut V,
        cx: &mut Context<V>,
        call: impl FnOnce() -> Result<T, ForgeError> + Send + 'static,
        land: impl FnOnce(&mut V, Result<T, ForgeError>, &mut Context<V>) + 'static,
    ) {
        let reads = (self.reads)(this);
        reads.out += 1;
        let round = reads.round;
        cx.spawn(async move |this, cx| {
            let answer = smol::unblock(call).await;
            this.update(cx, |this, cx| {
                let reads = (self.reads)(this);
                if reads.round != round {
                    return;
                }
                reads.out -= 1;
                if let Err(error) = &answer
                    && error.is_transient()
                {
                    reads.failed = Some(error.clone());
                }
                land(this, answer, cx);
                self.landed(this, round, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A read of `round` has been taken in: when it was the last, the round
    /// is over.
    fn landed(self, this: &mut V, round: u64, cx: &mut Context<V>) {
        let reads = (self.reads)(this);
        if reads.round != round || reads.going() {
            return;
        }
        reads.slow = false;
        reads.clock = None;
        let failed = reads.failed.take();
        if std::mem::take(&mut reads.again) {
            (self.again)(this, cx);
            return;
        }
        match failed {
            Some(error) => {
                reads.failures = reads.failures.saturating_add(1);
                let wait = pause(&error, reads.failures);
                reads.retry = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |this, cx| (self.again)(this, cx)).ok();
                }));
            }
            None => reads.failures = 0,
        }
        (self.done)(this, cx);
    }

    /// Gives a round that looks stuck up, so that another can start at once.
    /// `true` when there was one.
    pub(crate) fn give_up(self, this: &mut V) -> bool {
        let reads = (self.reads)(this);
        let stuck = reads.going() && reads.slow();
        if stuck {
            reads.stop();
        }
        stuck
    }
}
