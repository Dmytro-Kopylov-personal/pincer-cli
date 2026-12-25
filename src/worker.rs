use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;

type Job = Box<dyn FnOnce() + Send + 'static>;

/// Fixed-size, bounded-queue background worker pool so rapid user actions,
/// speculative prefetches, hover previews, and article image downloads never
/// spawn unbounded OS threads or block the TUI event loop.
pub struct WorkerPool {
    tx: Option<SyncSender<Job>>,
}

impl WorkerPool {
    /// Spawns `num_workers` named background threads reading from a shared
    /// bounded channel of capacity `queue_capacity`.
    #[must_use]
    pub fn new(name_prefix: &str, num_workers: usize, queue_capacity: usize) -> Self {
        let workers = num_workers.max(1);
        let cap = queue_capacity.max(1);
        let (tx, rx) = mpsc::sync_channel::<Job>(cap);
        let shared_rx = Arc::new(Mutex::new(rx));

        for idx in 0..workers {
            let rx_clone = Arc::clone(&shared_rx);
            let _ = thread::Builder::new()
                .name(format!("{name_prefix}-{idx}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx_clone
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.recv()
                    };
                    match job {
                        Ok(task) => task(),
                        Err(_) => break,
                    }
                });
        }

        Self { tx: Some(tx) }
    }

    /// Non-blocking job submission. Returns `true` when queued and `false` if
    /// the queue is full (never blocks the caller).
    pub fn try_spawn<F>(&self, job: F) -> bool
    where
        F: FnOnce() + Send + 'static,
    {
        let Some(tx) = self.tx.as_ref() else {
            return false;
        };
        match tx.try_send(Box::new(job)) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        // Closing the channel lets idle workers exit cleanly.
        self.tx.take();
    }
}

#[cfg(test)]
mod tests {
    use super::WorkerPool;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    #[test]
    fn worker_pool_executes_jobs_and_rejects_overflow_without_blocking() {
        let pool = WorkerPool::new("test-pool", 1, 1);
        let gate = Arc::new(Barrier::new(2));
        let done = Arc::new(AtomicUsize::new(0));

        // Occupy the single worker thread.
        let g1 = Arc::clone(&gate);
        let d1 = Arc::clone(&done);
        assert!(pool.try_spawn(move || {
            g1.wait();
            d1.fetch_add(1, Ordering::SeqCst);
        }));

        // Give worker a brief moment to dequeue job 1 so the channel slot is open.
        std::thread::sleep(Duration::from_millis(20));

        // Fill the 1-slot queue.
        let d2 = Arc::clone(&done);
        assert!(pool.try_spawn(move || {
            d2.fetch_add(1, Ordering::SeqCst);
        }));

        // Queue is now full: third submission must fail fast instead of blocking.
        assert!(!pool.try_spawn(|| {}));

        // Unblock worker and verify both queued jobs complete.
        gate.wait();
        for _ in 0..50 {
            if done.load(Ordering::SeqCst) == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(done.load(Ordering::SeqCst), 2);
    }
}
