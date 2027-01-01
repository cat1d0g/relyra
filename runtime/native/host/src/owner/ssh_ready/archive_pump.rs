//! Isolated optional input side of the existing bounded pinned SSH Runner.
//! No process launch, arbitrary path or command authority here. Only a
//! consuming pre-hashed descriptor receipt; fixed memory and one write step.
use crate::{
    error::{Error, Result},
    owner::management_diagnostics::bundle_status::pinned_archive::{
        ArchiveBytes, ArchiveStream, CompletedArchive, ARCHIVE_CHUNK,
    },
};
use std::{
    io::{self, Write},
    time::Instant,
};

pub(super) struct ArchivePump {
    source: Option<ArchiveStream>,
    chunk: Vec<u8>,
    start: usize,
    end: usize,
}
const UNCONFIRMED: Error = Error::Project("Local archive transfer not confirmed");
impl ArchivePump {
    pub(super) fn new(source: ArchiveStream) -> Self {
        Self {
            source: Some(source),
            chunk: vec![0; ARCHIVE_CHUNK],
            start: 0,
            end: 0,
        }
    }
    /// At most one bounded kernel write. Caller shares its existing
    /// absolute deadline and nonblocking child's stdout/stderr drain loop.
    /// Final receipt only after exact full bytes are written and source
    /// digest, pinned path and EOF revalidate; OS write is not remote proof.
    pub(super) fn step(
        &mut self,
        writer: &mut impl Write,
        at: Instant,
    ) -> Result<Option<CompletedArchive>> {
        let source = self.source.as_mut().ok_or(UNCONFIRMED)?;
        source.verify(at).map_err(|_| UNCONFIRMED)?;
        if self.start == self.end && !source.complete_read() {
            self.start = 0;
            self.end = source
                .read_chunk(&mut self.chunk, at)
                .map_err(|_| UNCONFIRMED)?;
        }
        if self.start < self.end {
            // Exact source is revalidated by read_checked and at every
            // subsequent write, not just at initial capture.
            match writer.write(&self.chunk[self.start..self.end]) {
                Ok(0) => return Err(UNCONFIRMED),
                Ok(n) if n <= self.end - self.start => self.start += n,
                Ok(_) => return Err(UNCONFIRMED),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(None)
                }
                Err(_) => return Err(UNCONFIRMED),
            }
        }
        if self.start == self.end
            && self
                .source
                .as_ref()
                .is_some_and(ArchiveStream::complete_read)
        {
            let done = self.source.take().ok_or(UNCONFIRMED)?;
            return done.finish_pinned(at).map(Some).map_err(|_| UNCONFIRMED);
        }
        Ok(None)
    }
}
/// Synthetic fixture's fixed SHA-256 consumer reads stdin to EOF and
/// emits the exact canonical checksum receipt. Never return arbitrary
/// stdout or infer successful remote consumption from an exit code alone.
pub(super) fn confirm_consumer(bytes: ArchiveBytes, stdout: &[u8]) -> Result<ArchiveBytes> {
    let expected = format!("{}  -\n", crate::hex(&bytes.digest));
    if stdout != expected.as_bytes() {
        return Err(UNCONFIRMED);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::management_diagnostics::bundle_status::pinned_archive::tests::{at, Fixture};
    use sha2::{Digest, Sha256};
    struct Partial(Vec<u8>);
    impl Write for Partial {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let n = bytes.len().min(2);
            self.0.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn pending_verified_buffer_stops_after_source_drift() {
        let f = Fixture::new(b"1234567890");
        let mut pump = ArchivePump::new(f.capture().stream(at()).unwrap());
        let mut writer = Partial(Vec::new());
        assert!(pump.step(&mut writer, at()).unwrap().is_none());
        assert_eq!(writer.0, b"12");
        std::fs::write(&f.archive, b"12modified").unwrap();
        assert!(pump.step(&mut writer, at()).is_err());
        assert_eq!(writer.0, b"12");
    }
    #[test]
    fn actual_receipt_only_after_all_partial_writes_and_exact_consumer_ack() {
        let raw = b"1234567890";
        let f = Fixture::new(raw);
        let mut pump = ArchivePump::new(f.capture().stream(at()).unwrap());
        let mut writer = Partial(Vec::new());
        for _ in 0..4 {
            assert!(pump.step(&mut writer, at()).unwrap().is_none());
        }
        let completed = pump.step(&mut writer, at()).unwrap().unwrap();
        let receipt = completed.verify(at()).unwrap();
        assert_eq!(writer.0, raw);
        assert_eq!(
            receipt,
            ArchiveBytes {
                size: raw.len() as u64,
                digest: Sha256::digest(raw).into()
            }
        );
        let ack = format!("{}  -\n", crate::hex(&receipt.digest));
        assert_eq!(confirm_consumer(receipt, ack.as_bytes()).unwrap(), receipt);
        assert!(confirm_consumer(receipt, b"").is_err());
        assert!(confirm_consumer(receipt, format!("{ack}extra").as_bytes()).is_err());
        assert!(confirm_consumer(receipt, format!("{}  -\n", "0".repeat(64)).as_bytes()).is_err());
        // Consumer ack from the old bytes is not sufficient when the pinned
        // local cache changed after EOF and before final acknowledgement.
        std::fs::write(&f.archive, b"abcdefghij").unwrap();
        assert!(completed.verify(at()).is_err());
    }
}
