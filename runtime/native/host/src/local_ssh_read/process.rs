//! Exact bounded local child. Stdin is closed except the typed locale-package
//! transfer, which consumes a previously opened bounded regular file.
use super::*;
use std::io::Read;
use std::process::{Child, ExitStatus, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
const LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(12);
static POISONED: AtomicBool = AtomicBool::new(false);
static QUARANTINE: Mutex<Vec<Child>> = Mutex::new(Vec::new());
#[derive(Default)]
pub(in crate::qmp_registry) struct ReadRunner {
    uncertain: Option<Child>,
    last_stderr: Vec<u8>,
}
#[derive(Debug)]
pub(in crate::qmp_registry) struct Reply {
    pub(in crate::qmp_registry) status: ExitStatus,
    pub(in crate::qmp_registry) stdout: Vec<u8>,
    pub(in crate::qmp_registry) host_pin_rejected: bool,
}
impl Reply {
    #[allow(dead_code)] // existing staged read/bootstrap adapter
    pub(in crate::qmp_registry) fn readiness(&self) -> Readiness {
        if self.linux() {
            Readiness::Ready
        } else if self.host_pin_rejected {
            Readiness::HostPinRejected
        } else {
            Readiness::Unavailable
        }
    }
    pub(in crate::qmp_registry) fn linux(&self) -> bool {
        self.status.success()
            && std::str::from_utf8(&self.stdout).is_ok_and(|s| s.trim() == "Linux")
    }
}
pub(in crate::qmp_registry) fn nonblocking(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
pub(in crate::qmp_registry) fn drain(pipe: &mut impl Read, buf: &mut Vec<u8>) -> Result<bool> {
    let mut chunk = [0; 4096];
    match pipe.read(&mut chunk) {
        Ok(0) => Ok(true),
        Ok(n) => {
            if buf.len() + n > LIMIT {
                return Err(Error::Project("Local SSH output limit exceeded"));
            }
            buf.extend_from_slice(&chunk[..n]);
            Ok(false)
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}
impl ReadRunner {
    pub(super) fn diagnostic_stderr(&self) -> &[u8] {
        &self.last_stderr
    }
    pub(in crate::qmp_registry) fn ready_to_shutdown(&self) -> bool {
        self.uncertain.is_none() && !POISONED.load(Ordering::Acquire)
    }
    pub(in crate::qmp_registry) fn poison_child(&mut self, child: Child) -> Error {
        POISONED.store(true, Ordering::Release);
        self.uncertain = Some(child);
        Error::State("Uncertain local SSH cleanup; supervisor required")
    }
    #[allow(dead_code)] // existing staged read/bootstrap adapter
    pub(in crate::qmp_registry) fn verify(&mut self, identity: &Identity) -> Result<Readiness> {
        let mut cmd = identity.command()?;
        let reply = self.run(&mut cmd, DEADLINE)?;
        identity.check()?;
        Ok(reply.readiness())
    }
    #[allow(dead_code)] // existing staged read/bootstrap adapter
    pub(in crate::qmp_registry) fn run(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
    ) -> Result<Reply> {
        self.run_with(cmd, deadline, Child::try_wait, cleanup)
    }
    pub(in crate::qmp_registry) fn run_cancelled(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
        cancel: &AtomicBool,
    ) -> Result<Reply> {
        self.run_loop(cmd, deadline, Some(cancel), None, Child::try_wait, cleanup)
    }
    #[allow(dead_code)] // existing staged read/bootstrap adapter and tests
    fn run_with(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
        wait: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
        clean: impl FnMut(&mut Child) -> Result<()>,
    ) -> Result<Reply> {
        self.run_loop(cmd, deadline, None, None, wait, clean)
    }
    /// Only the fixed locale-package adapter calls this. No caller-supplied
    /// arbitrary stdin or command is admitted at the owner boundary.
    pub(super) fn run_package_file(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
        file: File,
    ) -> Result<Reply> {
        self.run_loop(cmd, deadline, None, Some(file), Child::try_wait, cleanup)
    }
    fn run_loop(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
        cancel: Option<&AtomicBool>,
        input: Option<File>,
        mut wait: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
        mut clean: impl FnMut(&mut Child) -> Result<()>,
    ) -> Result<Reply> {
        self.last_stderr.clear();
        if !self.ready_to_shutdown() {
            return Err(Error::State("Uncertain local SSH cleanup"));
        }
        let cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
        if cancelled() {
            return Err(Error::Project("Local diagnostic cancelled"));
        }
        let mut child = cmd
            .stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut unknown_wait = false;
        let result = (|| -> Result<Reply> {
            let mut out = child.stdout.take().ok_or(Error::Invalid)?;
            let mut err = child.stderr.take().ok_or(Error::Invalid)?;
            nonblocking(out.as_raw_fd())?;
            nonblocking(err.as_raw_fd())?;
            let end = Instant::now().checked_add(deadline).ok_or(Error::Invalid)?;
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let (mut eof_out, mut eof_err, mut exit) = (false, false, None);
            loop {
                if cancelled() {
                    return Err(Error::Project("Local diagnostic cancelled"));
                }
                if Instant::now() >= end {
                    return Err(Error::Project("Local SSH readiness timeout"));
                }
                if !eof_out {
                    eof_out = drain(&mut out, &mut stdout)?;
                }
                if !eof_err {
                    eof_err = drain(&mut err, &mut stderr)?;
                }
                if exit.is_none() {
                    exit = match wait(&mut child) {
                        Ok(v) => v,
                        Err(e) => {
                            unknown_wait = true;
                            return Err(e.into());
                        }
                    };
                }
                if let Some(status) = exit.filter(|_| eof_out && eof_err) {
                    let host_pin_rejected = stderr
                        .windows(b"REMOTE HOST IDENTIFICATION HAS CHANGED!".len())
                        .any(|x| x == b"REMOTE HOST IDENTIFICATION HAS CHANGED!");
                    self.last_stderr = stderr;
                    return Ok(Reply {
                        status,
                        stdout,
                        host_pin_rejected,
                    });
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })();
        if result.is_err() && (unknown_wait || clean(&mut child).is_err()) {
            return Err(self.poison_child(child));
        }
        result
    }
}
pub(in crate::qmp_registry) fn cleanup(child: &mut Child) -> Result<()> {
    cleanup_with(child, Child::try_wait, Child::kill)
}
fn cleanup_with(
    child: &mut Child,
    mut wait: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
    mut kill: impl FnMut(&mut Child) -> io::Result<()>,
) -> Result<()> {
    if wait(child)?.is_some() {
        return Ok(());
    }
    // Any unknown kill/wait result is sticky uncertainty, never probe
    // or signal the possibly relinquished PID a second time.
    kill(child)?;
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if wait(child)?.is_some() {
            return Ok(());
        }
        if Instant::now() >= end {
            return Err(Error::State("Uncertain local SSH cleanup"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Drop for ReadRunner {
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
    #[test]
    #[ignore = "explicit isolated lost-child wait ownership witness; process poison is permanent"]
    fn lost_wait_no_retry_or_signal_and_sticky_quarantine() {
        let mut runner = ReadRunner::default();
        let mut probes = 0;
        let mut cleanups = 0;
        // Exact synthetic child exits locally. Fault injection models a
        // competing reaper by waitpid-ing ONLY this direct child, then
        // actual Child::try_wait observes ECHILD. No live child is left.
        let result = runner.run_with(
            &mut Command::new("/usr/bin/true"),
            Duration::from_secs(2),
            |child| {
                probes += 1;
                let mut status = 0;
                let pid = i32::try_from(child.id()).unwrap();
                assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
                let error = child.try_wait().unwrap_err();
                assert_eq!(error.raw_os_error(), Some(libc::ECHILD));
                Err(error)
            },
            |_| {
                cleanups += 1;
                Err(Error::Invalid)
            },
        );
        assert!(result.is_err());
        assert_eq!(probes, 1);
        assert_eq!(cleanups, 0);
        assert!(!runner.ready_to_shutdown());
        drop(runner);
        assert_eq!(QUARANTINE.lock().unwrap().len(), 1);
        assert!(!ReadRunner::default().ready_to_shutdown());
        assert!(ReadRunner::default()
            .run(&mut Command::new("/usr/bin/true"), Duration::from_secs(1))
            .is_err());
    }
    #[test]
    fn failed_kill_never_rechecks_wait_or_signals() {
        // Reap the synthetic child first; the following calls are injected
        // observations, not actual signals. No test orphan can remain.
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        let mut waits = 0;
        let mut kills = 0;
        let result = cleanup_with(
            &mut child,
            |_| {
                waits += 1;
                Ok(None)
            },
            |_| {
                kills += 1;
                Err(io::Error::from_raw_os_error(libc::ESRCH))
            },
        );
        assert!(result.is_err());
        assert_eq!(waits, 1);
        assert_eq!(kills, 1);
    }
}
