//! Staged archive-only input transport, with shared read runner and exact cleanup fence.
use super::*;
use crate::owner::management_diagnostics::bundle_status::pinned_archive::{
    ArchiveBytes, ArchiveStream, CompletedArchive,
};
use crate::qmp_registry::local_ssh_read::{cleanup, drain, nonblocking, ReadRunner, Reply};
#[path = "archive_pump.rs"]
mod archive_pump;
use archive_pump::{confirm_consumer, ArchivePump};
use std::process::{Child, ExitStatus, Stdio};
use std::time::Duration;
#[derive(Default)]
pub(super) struct Runner {
    read: ReadRunner,
    archive_attempted: bool,
}
pub(super) trait FixtureReply {
    fn into_diagnostic(
        self,
    ) -> Result<crate::owner::management_diagnostics::guest_status::ProbeReply>;
    fn into_expected_status_failure(
        self,
    ) -> Result<crate::owner::management_diagnostics::guest_status::ProbeReply>;
}
impl FixtureReply for Reply {
    fn into_diagnostic(
        self,
    ) -> Result<crate::owner::management_diagnostics::guest_status::ProbeReply> {
        if self.host_pin_rejected || self.status.code() == Some(255) {
            return Err(Error::Project("Local diagnostic SSH unavailable"));
        }
        crate::owner::management_diagnostics::guest_status::ProbeReply::checked(
            self.status.success(),
            self.stdout,
        )
    }
    fn into_expected_status_failure(
        self,
    ) -> Result<crate::owner::management_diagnostics::guest_status::ProbeReply> {
        if self.host_pin_rejected || self.status.code() != Some(1) {
            return Err(Error::Project("Synthetic upstream exit was not confirmed"));
        }
        crate::owner::management_diagnostics::guest_status::ProbeReply::checked(false, self.stdout)
    }
}
impl Runner {
    pub(super) fn ready_to_shutdown(&self) -> bool {
        self.read.ready_to_shutdown()
    }
    pub(super) fn verify(&mut self, identity: &Identity) -> Result<Readiness> {
        self.read.verify(identity)
    }
    pub(super) fn run(&mut self, cmd: &mut Command, deadline: Duration) -> Result<Reply> {
        self.read.run(cmd, deadline)
    }
    /// Unregistered prerequisite only: existing fixed command constructor
    /// will supply the already approved synthetic/archived consumer; no
    /// generic command endpoint. Never return raw stdout or retry a claimed
    /// archive on the same retained Runner.
    pub(super) fn run_archive(
        &mut self,
        cmd: &mut Command,
        stream: ArchiveStream,
        timeout: Duration,
    ) -> Result<ArchiveBytes> {
        const FAILED: Error = Error::Project("Local archive transfer not confirmed");
        if !self.ready_to_shutdown() {
            return Err(Error::State(
                "Uncertain local SSH cleanup; supervisor required",
            ));
        }
        if self.archive_attempted || timeout.is_zero() || timeout > Duration::from_secs(240) {
            return Err(FAILED);
        }
        let end = Instant::now().checked_add(timeout).ok_or(FAILED)?;
        stream.verify(end).map_err(|_| FAILED)?;
        self.archive_attempted = true;
        let result = self.run_loop(cmd, timeout, Some((stream, end)), Child::try_wait, cleanup);
        let (reply, bytes) = match result {
            Ok(outcome) => outcome,
            Err(_) if !self.ready_to_shutdown() => {
                return Err(Error::State(
                    "Uncertain local SSH cleanup; supervisor required",
                ))
            }
            Err(_) => return Err(FAILED),
        };
        if Instant::now() >= end || !reply.status.success() || reply.host_pin_rejected {
            return Err(FAILED);
        }
        let completed = bytes.ok_or(FAILED)?;
        let receipt = confirm_consumer(completed.verify(end).map_err(|_| FAILED)?, &reply.stdout)?;
        // Keep exact source pinned through the acknowledgement decision.
        if completed.verify(end).map_err(|_| FAILED)? != receipt {
            return Err(FAILED);
        }
        if Instant::now() >= end {
            return Err(FAILED);
        }
        Ok(receipt)
    }
    fn run_loop(
        &mut self,
        cmd: &mut Command,
        deadline: Duration,
        input: Option<(ArchiveStream, Instant)>,
        mut wait: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>,
        mut clean: impl FnMut(&mut Child) -> Result<()>,
    ) -> Result<(Reply, Option<CompletedArchive>)> {
        if !self.ready_to_shutdown() {
            return Err(Error::State("Uncertain local SSH cleanup"));
        }
        let has_input = input.is_some();
        let mut child = cmd
            .stdin(if has_input {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut unknown_wait = false;
        let result = (|| -> Result<(Reply, Option<CompletedArchive>)> {
            let mut out = child.stdout.take().ok_or(Error::Invalid)?;
            let mut err = child.stderr.take().ok_or(Error::Invalid)?;
            nonblocking(out.as_raw_fd())?;
            nonblocking(err.as_raw_fd())?;
            let (mut pump, end) = match input {
                Some((source, end)) => (Some(ArchivePump::new(source)), end),
                None => (
                    None,
                    Instant::now().checked_add(deadline).ok_or(Error::Invalid)?,
                ),
            };
            let mut stdin = if has_input {
                let stream = child.stdin.take().ok_or(Error::Invalid)?;
                nonblocking(stream.as_raw_fd())?;
                Some(stream)
            } else {
                None
            };
            let mut archive_bytes = None;
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let (mut eof_out, mut eof_err, mut exit) = (false, false, None);
            loop {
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
                if let Some(active) = pump.as_mut() {
                    // A zero/nonzero exit while source is only partly
                    // delivered can never authorize a completed transfer.
                    if exit.is_some() {
                        return Err(Error::Project("Local archive transfer not confirmed"));
                    }
                    if let Some(bytes) = active.step(stdin.as_mut().ok_or(Error::Invalid)?, end)? {
                        archive_bytes = Some(bytes);
                        pump = None;
                        stdin.take(); // explicit EOF only after local verified bytes
                    }
                }
                if let Some(status) = exit.filter(|_| eof_out && eof_err) {
                    return Ok((
                        Reply {
                            status,
                            stdout,
                            // Fixed C-locale OpenSSH diagnostic is used solely
                            // for synthetic proof. Never return or log stderr.
                            host_pin_rejected: stderr
                                .windows(b"REMOTE HOST IDENTIFICATION HAS CHANGED!".len())
                                .any(|x| x == b"REMOTE HOST IDENTIFICATION HAS CHANGED!"),
                        },
                        archive_bytes,
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })();
        // Exact Child only, never raw PID. Do not signal on unknown wait
        // result; preserve ownership and report sticky uncertainty instead.
        if result.is_err() && (unknown_wait || clean(&mut child).is_err()) {
            return Err(self.read.poison_child(child));
        }
        result
    }
}
#[cfg(test)]
mod archive_tests {
    use super::*;
    use crate::owner::management_diagnostics::bundle_status::pinned_archive::tests::{at, Fixture};
    use sha2::{Digest, Sha256};
    fn consumer() -> Command {
        #[cfg(target_os = "macos")]
        {
            let mut command = Command::new("/usr/bin/shasum");
            command.args(["-a", "256"]);
            command
        }
        #[cfg(not(target_os = "macos"))]
        {
            Command::new("/usr/bin/sha256sum")
        }
    }
    #[test]
    fn actual_fixed_checksum_child_exact_pinned_receipt_and_no_replay() {
        let raw = b"synthetic archive bytes, no actual package";
        let f = Fixture::new(raw);
        let mut runner = Runner::default();
        let stream = f.capture().stream(at()).unwrap();
        let receipt = runner
            .run_archive(&mut consumer(), stream, Duration::from_secs(4))
            .unwrap();
        assert_eq!(
            receipt,
            ArchiveBytes {
                size: raw.len() as u64,
                digest: Sha256::digest(raw).into()
            }
        );
        assert!(runner
            .run_archive(
                &mut consumer(),
                f.capture().stream(at()).unwrap(),
                Duration::from_secs(4)
            )
            .is_err());
        assert!(runner.ready_to_shutdown());
    }
    #[test]
    fn zero_exit_without_exact_receipt_and_early_exit_never_succeed() {
        for data in [vec![0x41; 8], vec![0x41; 256 * 1024]] {
            let f = Fixture::new(&data);
            let mut runner = Runner::default();
            let mut child = Command::new("/usr/bin/true");
            assert!(runner
                .run_archive(
                    &mut child,
                    f.capture().stream(at()).unwrap(),
                    Duration::from_secs(3)
                )
                .is_err());
            assert!(runner.ready_to_shutdown());
            assert!(runner.archive_attempted);
            assert!(runner
                .run_archive(
                    &mut consumer(),
                    f.capture().stream(at()).unwrap(),
                    Duration::from_secs(3)
                )
                .is_err());
        }
    }
    #[test]
    fn timeout_or_output_overflow_cleanup_exact_child_no_replay() {
        let data = vec![0x42; 256 * 1024];
        let f = Fixture::new(&data);
        let mut runner = Runner::default();
        let mut child = Command::new("/bin/sleep");
        child.arg("1");
        assert!(runner
            .run_archive(
                &mut child,
                f.capture().stream(at()).unwrap(),
                Duration::from_millis(45)
            )
            .is_err());
        assert!(runner.ready_to_shutdown());
        assert!(runner.archive_attempted);
        assert!(runner
            .run_archive(
                &mut consumer(),
                f.capture().stream(at()).unwrap(),
                Duration::from_secs(3)
            )
            .is_err());
        // Ordinary read-only diagnostics can still run after exact cleanup.
        assert!(runner
            .run(&mut Command::new("/usr/bin/true"), Duration::from_secs(2))
            .unwrap()
            .status
            .success());
        let mut runner = Runner::default();
        assert!(runner
            .run_archive(
                &mut Command::new("/bin/cat"),
                f.capture().stream(at()).unwrap(),
                Duration::from_secs(3)
            )
            .is_err());
        assert!(runner.ready_to_shutdown());
        assert!(runner.archive_attempted);
    }
    #[test]
    fn stale_source_before_spawn_never_admits_or_replays_receipt() {
        let f = Fixture::new(b"original");
        let stream = f.capture().stream(at()).unwrap();
        fs::write(&f.archive, b"modified").unwrap();
        let mut runner = Runner::default();
        // A nonexistent child path would fail spawn; stale receipt must
        // reject before any child attempt or generation fence.
        assert!(runner
            .run_archive(
                &mut Command::new("/nonexistent-lyra-synthetic"),
                stream,
                Duration::from_secs(3)
            )
            .is_err());
        assert!(!runner.archive_attempted);
        assert!(runner.ready_to_shutdown());
    }
}
