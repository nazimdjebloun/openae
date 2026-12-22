//! A write-behind queue: the newest content of each file is written in order,
//! one write at a time.
//!
//! Callers queue operations as they happen (the operation carries the full
//! content to write). Queuing drops any older pending operation for the same
//! file, so only the newest content of each file is written. The actual write
//! runs on a background thread: [`Queue::write_pending`] takes every pending
//! operation and performs them in order. On failure the failed operation and
//! everything after it go back to the front of the queue, unless something
//! newer for the same file arrived meanwhile.

use std::mem;

use parking_lot::{Mutex, MutexGuard};

/// Pending operations and the writer lock that keeps writes in order.
///
/// `superseded_by(old, new)` says whether `new` writes the same file as
/// `old`, making `old` pointless to perform.
pub struct Queue<O> {
    ops: Mutex<Vec<O>>,
    /// Held across a write so writes happen one at a time, in order.
    writer: Mutex<()>,
    superseded_by: fn(&O, &O) -> bool,
}

impl<O> Queue<O> {
    /// An empty queue. `superseded_by` must be a pure function: it is called
    /// under the queue's lock.
    pub fn new(superseded_by: fn(&O, &O) -> bool) -> Self {
        Self {
            ops: Mutex::new(Vec::new()),
            writer: Mutex::new(()),
            superseded_by,
        }
    }

    /// Queues `op`, dropping any pending op for the same file.
    pub fn queue(&self, op: O) {
        let mut ops = self.ops();
        ops.retain(|queued| !(self.superseded_by)(queued, &op));
        ops.push(op);
    }

    /// Whether nothing is waiting to be written.
    pub fn is_empty(&self) -> bool {
        self.ops().is_empty()
    }

    /// Performs every pending op in order. On failure the failed op and the
    /// ones after it go back to the front of the queue unless something newer
    /// for the same file was queued meanwhile; those newer ops stay behind
    /// them.
    ///
    /// # Errors
    ///
    /// Returns the first error `perform` gave, as its string.
    pub fn write_pending(
        &self,
        mut perform: impl FnMut(&O) -> Result<(), String>,
    ) -> Result<(), String> {
        let _writer = self.writer.lock();
        let ops = mem::take(&mut *self.ops());
        let mut ops = ops.into_iter();
        while let Some(op) = ops.next() {
            if let Err(err) = perform(&op) {
                let mut queued = self.ops();
                let newer = mem::take(&mut *queued);
                queued.extend(
                    std::iter::once(op)
                        .chain(ops)
                        .filter(|old| !newer.iter().any(|new| (self.superseded_by)(old, new))),
                );
                queued.extend(newer);
                return Err(err);
            }
        }
        Ok(())
    }

    fn ops(&self) -> MutexGuard<'_, Vec<O>> {
        self.ops.lock()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::Queue;

    fn same_file(a: &(u8, &'static str), b: &(u8, &'static str)) -> bool {
        a.0 == b.0
    }

    #[test]
    fn queuing_the_same_file_keeps_only_the_newest() {
        let queue = Queue::new(same_file);
        queue.queue((1, "one"));
        queue.queue((2, "two-a"));
        queue.queue((1, "one-newer"));
        queue.queue((2, "two-b"));
        let mut seen = Vec::new();
        queue
            .write_pending(|op| {
                seen.push(*op);
                Ok(())
            })
            .expect("writes succeed");
        assert_eq!(seen, vec![(1, "one-newer"), (2, "two-b")]);
        assert!(queue.is_empty());
    }

    #[test]
    fn an_empty_queue_writes_nothing() {
        let queue: Queue<(u8, &'static str)> = Queue::new(same_file);
        let mut calls = 0;
        queue
            .write_pending(|_| {
                calls += 1;
                Ok(())
            })
            .expect("nothing to do");
        assert_eq!(calls, 0);
    }

    #[test]
    fn a_failure_keeps_the_failed_op_and_the_ones_after_it() {
        let queue = Queue::new(same_file);
        queue.queue((1, "one"));
        queue.queue((2, "two"));
        queue.queue((3, "three"));
        let result = queue.write_pending(|op| {
            if op.0 == 2 {
                Err("disk full".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(result, Err("disk full".to_owned()));
        // The failed op and every later one are still queued, in order.
        let mut seen = Vec::new();
        queue
            .write_pending(|op| {
                seen.push(*op);
                Ok(())
            })
            .expect("second write");
        assert_eq!(seen, vec![(2, "two"), (3, "three")]);
    }

    #[test]
    fn newer_ops_queued_during_a_failure_replace_the_old_ones() {
        let queue = Arc::new(Queue::new(same_file));
        queue.queue((1, "one"));
        queue.queue((2, "two"));
        queue.queue((3, "three"));
        let during = Arc::clone(&queue);
        let result = queue.write_pending(|op| {
            if op.0 == 2 {
                // Newer content for file 2 and a brand new file 4 arrive
                // while the failing write runs.
                during.queue((2, "two-newer"));
                during.queue((4, "four"));
                Err("can't write".to_owned())
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        let mut seen = Vec::new();
        queue
            .write_pending(|op| {
                seen.push(*op);
                Ok(())
            })
            .expect("second write");
        // File 2's failed old op was superseded; file 3 (unsuperseded) stays
        // in front of the newer ops, which keep their arrival order.
        assert_eq!(seen, vec![(3, "three"), (2, "two-newer"), (4, "four")]);
    }

    #[test]
    fn writes_run_one_at_a_time() {
        let queue = Arc::new(Queue::new(same_file));
        for i in 0..20u8 {
            queue.queue((i, "op"));
        }
        let active = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for _ in 0..4 {
            let queue = Arc::clone(&queue);
            let active = Arc::clone(&active);
            let max = Arc::clone(&max);
            threads.push(std::thread::spawn(move || {
                for _ in 0..5 {
                    let _ = queue.write_pending(|_| {
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        max.fetch_max(now, Ordering::SeqCst);
                        std::thread::yield_now();
                        active.fetch_sub(1, Ordering::SeqCst);
                        Ok(())
                    });
                }
            }));
        }
        for thread in threads {
            let _ = thread.join();
        }
        assert_eq!(max.load(Ordering::SeqCst), 1);
        assert!(queue.is_empty());
    }
}
