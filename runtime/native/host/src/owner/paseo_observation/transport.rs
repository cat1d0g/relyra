//! Bounded exact-Child transport for the reviewed, fixed read-only shim.
//! No arbitrary executable/argv/endpoint, process-group signal, implicit
//! retries or promise to contain unknown descendants. The real owner runner
//! stays in its already anchored Runtime group.
use super::{
    receipts::{self, Observation, Query, MAX_OUTPUT},
    snapshot::ReviewedSdk,
};
use crate::error::{Error, Result};
use std::{
    io::{self, Read, Write},
    os::fd::AsRawFd,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
const DEADLINE: Duration = Duration::from_secs(45);
const CLEANUP: Duration = Duration::from_secs(2);
const DENY: Error = Error::Project("Paseo did not confirm the requested observation");
const UNCERTAIN: Error =
    Error::State("Uncertain local Paseo observation cleanup; supervisor required");
static POISONED: AtomicBool = AtomicBool::new(false);
static QUARANTINE: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn nonblocking(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(DENY);
    }
    Ok(())
}
fn read_step(pipe: &mut impl Read, output: &mut Vec<u8>) -> Result<bool> {
    let mut buf = [0_u8; 4096];
    let cap = (MAX_OUTPUT - output.len() + 1).min(buf.len());
    match pipe.read(&mut buf[..cap]) {
        Ok(0) => Ok(true),
        Ok(n) => {
            if n > MAX_OUTPUT - output.len() {
                return Err(DENY);
            }
            output.extend_from_slice(&buf[..n]);
            Ok(false)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(DENY),
    }
}
fn write_step(pipe: &mut impl Write, input: &[u8], sent: &mut usize) -> Result<bool> {
    match pipe.write(&input[*sent..]) {
        Ok(0) => Err(DENY),
        Ok(n) => {
            *sent += n;
            Ok(*sent == input.len())
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(DENY),
    }
}
fn cleanup(child: &mut Child) -> Result<()> {
    cleanup_with(child, Child::try_wait, Child::kill, CLEANUP)
}
fn cleanup_with<T>(
    child: &mut T,
    mut wait: impl FnMut(&mut T) -> io::Result<Option<ExitStatus>>,
    mut kill: impl FnMut(&mut T) -> io::Result<()>,
    budget: Duration,
) -> Result<()> {
    if wait(child).map_err(|_| UNCERTAIN)?.is_some() {
        return Ok(());
    }
    kill(child).map_err(|_| UNCERTAIN)?;
    let deadline = Instant::now() + budget;
    loop {
        if wait(child).map_err(|_| UNCERTAIN)?.is_some() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(UNCERTAIN);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn finish_verified(
    answer: Result<Observation>,
    deadline: Instant,
    now: Instant,
) -> Result<Observation> {
    if now >= deadline {
        return Err(DENY);
    }
    answer
}
pub(crate) struct Runner {
    sdk: ReviewedSdk,
    uncertain: Option<Child>,
}
impl Runner {
    pub(crate) fn new(sdk: ReviewedSdk) -> Self {
        Self {
            sdk,
            uncertain: None,
        }
    }
    pub(crate) fn ready_to_shutdown(&self) -> bool {
        self.uncertain.is_none() && !POISONED.load(Ordering::Acquire)
    }
    pub(crate) fn observe(&mut self, query: &Query) -> Result<Observation> {
        self.observe_bounded(query, DEADLINE)
    }
    fn observe_bounded(&mut self, query: &Query, budget: Duration) -> Result<Observation> {
        if !self.ready_to_shutdown() {
            return Err(UNCERTAIN);
        }
        let input = query.encoded()?;
        let deadline = Instant::now() + budget;
        self.sdk.verify()?;
        if Instant::now() >= deadline {
            return Err(DENY);
        }
        let mut child = Command::new(self.sdk.node())
            .args(["--no-global-search-paths", "--"])
            .arg(self.sdk.shim())
            .current_dir(self.sdk.root())
            .env_clear()
            .env("HOME", self.sdk.root())
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| DENY)?;
        let mut unknown_wait = false;
        let mut reaped = false;
        let answer = (|| {
            let mut input_pipe = Some(child.stdin.take().ok_or(DENY)?);
            let mut output_pipe = child.stdout.take().ok_or(DENY)?;
            nonblocking(input_pipe.as_ref().ok_or(DENY)?.as_raw_fd())?;
            nonblocking(output_pipe.as_raw_fd())?;
            let mut sent = 0;
            let mut output = Vec::new();
            let mut eof = false;
            let mut exit = None;
            loop {
                if Instant::now() >= deadline {
                    return Err(DENY);
                }
                if let Some(stdin) = input_pipe.as_mut() {
                    if write_step(stdin, &input, &mut sent)? {
                        input_pipe = None;
                    }
                }
                if !eof {
                    eof = read_step(&mut output_pipe, &mut output)?;
                }
                if exit.is_none() {
                    exit = match child.try_wait() {
                        Ok(v) => v,
                        Err(_) => {
                            unknown_wait = true;
                            return Err(UNCERTAIN);
                        }
                    };
                    if exit.is_some() {
                        reaped = true;
                    }
                }
                if let Some(status) = exit.filter(|_| eof && input_pipe.is_none()) {
                    if !status.success() {
                        return Err(DENY);
                    }
                    return receipts::parse(query, &output);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })();
        // If wait ownership became uncertain, never probe/signal a potentially
        // recycled PID. Preserve the exact Child handle for the owner fence.
        if answer.is_err() && !reaped && (unknown_wait || cleanup(&mut child).is_err()) {
            POISONED.store(true, Ordering::Release);
            self.uncertain = Some(child);
            return Err(UNCERTAIN);
        }
        self.sdk.verify()?;
        finish_verified(answer, deadline, Instant::now())
    }
    #[cfg(test)]
    pub(super) fn fixture_deadline(&mut self, q: &Query, budget: Duration) -> Result<Observation> {
        self.observe_bounded(q, budget)
    }
}
impl Drop for Runner {
    fn drop(&mut self) {
        if let Some(child) = self.uncertain.take() {
            POISONED.store(true, Ordering::Release);
            QUARANTINE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(child);
        }
    }
}
#[cfg(test)]
mod fault_tests {
    use super::*;
    use std::{cell::RefCell, os::unix::process::ExitStatusExt};
    #[test]
    fn late_post_verification_never_returns_positive_receipt() {
        let t = Instant::now();
        let deadline = t + Duration::from_secs(1);
        let positive = || {
            Observation::Registration(super::super::receipts::HostRegistration {
                vm: "lyra-qemu-test".into(),
                registration_id: "reg".into(),
                server_id: Some("srv".into()),
                enabled: true,
                status: super::super::receipts::HostStatus::Online,
            })
        };
        assert!(finish_verified(Ok(positive()), deadline, t).is_ok());
        assert!(finish_verified(Ok(positive()), deadline, deadline).is_err());
        assert!(finish_verified(
            Ok(positive()),
            deadline,
            deadline + Duration::from_millis(1)
        )
        .is_err());
    }
    #[test]
    fn uncertain_exact_child_wait_or_kill_never_replayed() {
        for fault in 0..3 {
            let trace = RefCell::new(Vec::new());
            let mut child = 0;
            let err = || io::Error::other("synthetic ownership failure");
            let result = cleanup_with(
                &mut child,
                |n| {
                    trace.borrow_mut().push("wait");
                    *n += 1;
                    if fault == 0 || fault == 2 && *n > 1 {
                        Err(err())
                    } else {
                        Ok(None)
                    }
                },
                |_| {
                    trace.borrow_mut().push("kill");
                    if fault == 1 {
                        Err(err())
                    } else {
                        Ok(())
                    }
                },
                Duration::from_millis(10),
            );
            assert!(result.is_err());
            assert_eq!(
                trace.into_inner(),
                match fault {
                    0 => vec!["wait"],
                    1 => vec!["wait", "kill"],
                    _ => vec!["wait", "kill", "wait"],
                }
            );
        }
        let mut child = ();
        assert!(cleanup_with(
            &mut child,
            |_| Ok(Some(ExitStatus::from_raw(0))),
            |_| panic!("signal after reap"),
            Duration::ZERO
        )
        .is_ok());
    }
}
