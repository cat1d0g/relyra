//! Interactive owner-local SSH transport. Only the pinned Identity creates
//! the child; the UI has neither command-line nor host SSH configuration input.
use super::{identity::Identity, process::cleanup, Result};
use lyra_runtime_core::console_session::ConsoleSession;
use std::{
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    sync::Arc,
};

pub(crate) struct Terminal {
    child: Child,
    session: Arc<ConsoleSession>,
}
impl Terminal {
    pub(super) fn start(identity: &Identity) -> Result<Self> {
        Self::start_command(identity.interactive_command()?)
    }
    fn start_command(mut command: Command) -> Result<Self> {
        let (owner, child_stream) = UnixStream::pair()?;
        // Use the exact same socket for the child's stdin/out/err. Remote SSH
        // has a forced PTY despite the local socket not being a terminal.
        let fd = |socket: UnixStream| Stdio::from(OwnedFd::from(socket));
        command
            .stdin(fd(child_stream.try_clone()?))
            .stdout(fd(child_stream.try_clone()?))
            .stderr(fd(child_stream));
        let session = Arc::new(ConsoleSession::from_owner_stream(owner)?);
        let child = command.spawn()?;
        // Command holds copies of all three descriptors until dropped. Closing
        // these is necessary for the reader to see EOF when SSH exits.
        drop(command);
        Ok(Self { child, session })
    }
    /// Reap a naturally ended SSH child without discarding unread output.
    pub(crate) fn reap_if_exited(&mut self) -> Result<()> {
        self.child.try_wait()?;
        Ok(())
    }
    pub(crate) fn session(&self) -> &Arc<ConsoleSession> {
        &self.session
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        self.session.close();
        // Direct Child handle only; no PID lookup. A cleanup uncertainty
        // aborts the owner for the existing runtime supervisor fence.
        if cleanup(&mut self.child).is_err() {
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyra_runtime_core::console_session::input_writer::InputWriteOutcome;
    use std::time::{Duration, Instant};

    #[test]
    fn exact_duplex_transport_interactive_bytes_and_child_reaped() {
        // Fixed test helper, not a VM, network or user command.
        let terminal = Terminal::start_command(Command::new("/bin/cat")).unwrap();
        let pid = terminal.child.id() as libc::pid_t;
        let session = terminal.session().clone();
        let deadline = Instant::now() + Duration::from_secs(2);
        // Includes shell editing/control bytes and UTF-8, no implicit newline.
        let input = "ё\x1b[A\x03\x7f";
        assert_eq!(
            session.send_owner_bounded(input, deadline),
            InputWriteOutcome::Sent
        );
        let mut output = Vec::new();
        let mut cursor = 0;
        while output.len() < input.len() {
            assert!(Instant::now() < deadline);
            let snap = session.snapshot(cursor).unwrap();
            assert!(!snap.lost);
            output.extend(snap.output);
            cursor = snap.cursor;
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(output, input.as_bytes());
        drop(terminal);
        assert!(session.is_closed());
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
            -1
        );
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
    }
}
