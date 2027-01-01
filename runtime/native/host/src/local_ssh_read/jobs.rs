//! Retains exactly one bounded read job for one live owned QMP generation.
//! State-pipe calls never wait for SSH I/O. All reads and cancellation happen
//! under the existing Runtime process group; uncertainty exits the worker.
use super::*;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{sync::mpsc, thread::JoinHandle};
const OWNER_WATCHDOG: Duration = Duration::from_secs(16);
const EXECUTE_LIMIT: Duration = Duration::from_secs(12);
const RECEIPT_LIMIT: Duration = Duration::from_secs(30);
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(3);

pub(in crate::qmp_registry) struct Job {
    pub(in crate::qmp_registry) ticket: u64,
    identity: Arc<Identity>,
    started: Instant,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<Value>>>,
    watchdog: Option<JoinHandle<()>>,
    result: Option<Result<Value>>,
    ready_after: Option<u64>,
}
impl Job {
    pub(in crate::qmp_registry) fn start(
        identity: Identity,
        query: Query,
        ticket: u64,
    ) -> Result<Self> {
        identity.check()?;
        Self::spawn(identity, ticket, move |identity, cancel| {
            let mut runner = ReadRunner::default();
            let result = (|| -> Result<Value> {
                identity.check()?;
                let mut command = identity.fixed_command(query.command())?;
                let reply = runner.run_cancelled(&mut command, EXECUTE_LIMIT, cancel)?;
                identity.check()?;
                query.result(reply)
            })();
            // Fixed SSH child never leaves the anchored ordinary owner group.
            // Unknown wait/cleanup cannot be converted into a normal error or
            // replay: worker death forces existing owner supervisor recovery.
            if !runner.ready_to_shutdown() {
                std::process::exit(1);
            }
            result
        })
    }
    fn spawn(
        identity: Identity,
        ticket: u64,
        work: impl FnOnce(&Identity, &AtomicBool) -> Result<Value> + Send + 'static,
    ) -> Result<Self> {
        if ticket == 0 {
            return Err(Error::Invalid);
        }
        let identity = Arc::new(identity);
        let cancel = Arc::new(AtomicBool::new(false));
        let id = identity.clone();
        let flag = cancel.clone();
        let (finished, observed) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("local-read".into())
            .spawn(move || {
                // A panic after Child spawn cannot leave an ordinary worker alive
                // with unknown child ownership. No detached process session.
                let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&id, &flag)
                })) {
                    Ok(r) => r,
                    Err(_) => std::process::exit(1),
                };
                let _ = finished.send(());
                result
            })?;
        let watchdog = match std::thread::Builder::new()
            .name("local-read-deadline".into())
            .spawn(move || {
                // A caller which disappears or a stuck local syscall cannot leave
                // the owner alive past the bounded cleanup deadline with an
                // unproven child. This is an anchored-session failure, never a
                // detached helper retry or guessed PID signal.
                if observed.recv_timeout(OWNER_WATCHDOG).is_err() {
                    std::process::exit(1);
                }
            }) {
            Ok(w) => w,
            Err(e) => {
                cancel.store(true, Ordering::Release);
                drop(bounded_join(worker));
                return Err(e.into());
            }
        };
        Ok(Self {
            ticket,
            identity,
            started: Instant::now(),
            cancelled: cancel,
            worker: Some(worker),
            watchdog: Some(watchdog),
            result: None,
            ready_after: None,
        })
    }
    pub(in crate::qmp_registry) fn expired(&self) -> bool {
        self.started.elapsed() >= RECEIPT_LIMIT
    }
    pub(in crate::qmp_registry) fn invalidate(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.result = None;
        self.ready_after = None;
    }
    pub(in crate::qmp_registry) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub(in crate::qmp_registry) fn refresh(&mut self, scope_ok: bool, sequence: u64) -> bool {
        if !scope_ok || self.expired() || (!self.cancelled() && self.identity.check().is_err()) {
            self.invalidate();
        }
        if self.worker.as_ref().is_some_and(|w| w.is_finished())
            && self.watchdog.as_ref().is_some_and(|w| w.is_finished())
        {
            if self
                .watchdog
                .take()
                .expect("finished watchdog")
                .join()
                .is_err()
            {
                std::process::exit(1);
            }
            let result = self
                .worker
                .take()
                .expect("finished join")
                .join()
                .unwrap_or_else(|_| std::process::exit(1));
            if !self.cancelled() {
                self.result = Some(result);
                self.ready_after = Some(sequence);
            }
        }
        self.worker.is_none()
    }
    pub(in crate::qmp_registry) fn can_collect(&self, sequence: u64) -> bool {
        !self.cancelled()
            && !self.expired()
            && self.worker.is_none()
            && self.ready_after.is_some_and(|s| sequence > s)
    }
    pub(in crate::qmp_registry) fn collect(mut self, sequence: u64) -> Result<Value> {
        if !self.can_collect(sequence) {
            return Err(stale());
        }
        self.identity.check()?;
        self.result.take().ok_or(Error::Invalid)?
    }
    #[cfg(test)]
    pub(in crate::qmp_registry) fn synthetic(
        identity: Identity,
        ticket: u64,
        work: impl FnOnce(&Identity, &AtomicBool) -> Result<Value> + Send + 'static,
    ) -> Result<Self> {
        Self::spawn(identity, ticket, work)
    }
}
fn bounded_join<T>(worker: JoinHandle<T>) -> T {
    let deadline = Instant::now() + SHUTDOWN_LIMIT;
    while !worker.is_finished() {
        if Instant::now() >= deadline {
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    worker.join().unwrap_or_else(|_| std::process::exit(1))
}
impl Drop for Job {
    fn drop(&mut self) {
        self.invalidate();
        if let Some(worker) = self.worker.take() {
            drop(bounded_join(worker));
        }
        if let Some(watchdog) = self.watchdog.take() {
            bounded_join(watchdog);
        }
    }
}
