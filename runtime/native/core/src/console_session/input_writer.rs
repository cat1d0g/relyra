//! Bounded owner input primitive: same console and low-level write path as
//! bootstrap, but the deadline includes waiting for the writer mutex.
use super::{ConsoleSession, RETRY};
use std::{sync::TryLockError, thread, time::Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputNotStarted {
    Invalid,
    Closed,
    TimedOut,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputWriteOutcome {
    Sent,
    NotStarted(InputNotStarted),
    /// The original write path returned an error after entry. Even if no
    /// bytes actually reached the peer, do not assume it is safe to replay.
    Uncertain,
}

impl ConsoleSession {
    pub fn send_owner_bounded(&self, text: &str, deadline: Instant) -> InputWriteOutcome {
        use InputNotStarted::*;
        use InputWriteOutcome::*;
        if text.chars().count() > 2048 {
            return NotStarted(Invalid);
        }
        let mut slot = loop {
            if self.is_closed() {
                return NotStarted(Closed);
            }
            if Instant::now() >= deadline {
                return NotStarted(TimedOut);
            }
            match self.writer.try_lock() {
                Ok(slot) => break slot,
                Err(TryLockError::Poisoned(_)) => return NotStarted(Unavailable),
                Err(TryLockError::WouldBlock) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return NotStarted(TimedOut);
                    }
                    thread::sleep(RETRY.min(left));
                }
            }
        };
        if Instant::now() >= deadline {
            return NotStarted(TimedOut);
        }
        if self.is_closed() {
            return NotStarted(Closed);
        }
        let Some(writer) = slot.as_mut() else {
            return NotStarted(Closed);
        };
        match self.write_locked(writer, text.as_bytes(), Some(deadline)) {
            Ok(()) => Sent,
            Err(_) => Uncertain,
        }
    }
}

#[cfg(test)]
#[path = "input_writer_tests.rs"]
mod tests;

/// Only used by the explicitly admitted stopped synthetic owner fixture.
/// No socket paths, VM, shell, guest or shared filesystem. Both ends are
/// process-local fresh descriptors connected solely to one another.
pub fn owner_input_fixture_pair(
) -> std::io::Result<(ConsoleSession, std::os::unix::net::UnixStream)> {
    let (a, b) = std::os::unix::net::UnixStream::pair()?;
    Ok((ConsoleSession::from_stream(a)?, b))
}
