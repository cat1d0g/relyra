//! Isolated typed archive transport prerequisite. Existing cache readiness
//! remains metadata-only. Explicit future owner install may capture ONLY the
//! fixed local architecture/version bundle and descriptor; no request path,
//! network, extraction, executable, provider, or installation effect here.
use super::{bad, id, open, private, same, Architecture, META_LIMIT, VERSION};
use crate::{state::StateRoot, strict_json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    os::unix::fs::{FileExt, OpenOptionsExt},
    sync::Arc,
    time::Instant,
};
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
pub(crate) const ARCHIVE_CHUNK: usize = 64 * 1024;
fn deadline(at: Instant) -> io::Result<()> {
    if Instant::now() >= at {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Local package verification deadline exceeded",
        ))
    } else {
        Ok(())
    }
}
fn sha(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0; 32];
    for (i, pair) in value.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}
pub(crate) struct PinnedArchive {
    state: Arc<StateRoot>,
    root: File,
    root_id: (u64, u64),
    cache: File,
    paseo: File,
    archive: File,
    descriptor: File,
    archive_stamp: Metadata,
    descriptor_stamp: Metadata,
    arch: Architecture,
    digest: [u8; 32],
}
impl PinnedArchive {
    /// Hash the complete pinned local descriptor-owned bytes before the
    /// caller may perform any process/SSH effect, matching old digest check;
    /// then stream the same open FD, not a path re-opened after verification.
    #[cfg(test)]
    pub(crate) fn capture(
        state: Arc<StateRoot>,
        arch: Architecture,
        at: Instant,
    ) -> io::Result<Self> {
        Self::capture_expected(state, arch, at, None)
    }
    pub(crate) fn capture_fixture(
        state: Arc<StateRoot>,
        arch: Architecture,
        at: Instant,
        expected: ArchiveBytes,
    ) -> io::Result<Self> {
        Self::capture_expected(state, arch, at, Some(expected))
    }
    fn capture_expected(
        state: Arc<StateRoot>,
        arch: Architecture,
        at: Instant,
        expected: Option<ArchiveBytes>,
    ) -> io::Result<Self> {
        deadline(at)?;
        state.verify().map_err(|_| bad())?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(state.path())?;
        let m = root.metadata()?;
        if !private(&m, true) || id(&m) != id(&fs::symlink_metadata(state.path())?) {
            return Err(bad());
        }
        let cache = open(&root, c"cache", true)?;
        let paseo = open(&cache, c"paseo", true)?;
        let (a, bundle, desc) = arch.names();
        let archive = open(&paseo, bundle, false)?;
        let mut descriptor = open(&paseo, desc, false)?;
        let archive_stamp = archive.metadata()?;
        let descriptor_stamp = descriptor.metadata()?;
        if archive_stamp.len() == 0
            || archive_stamp.len() >= MAX_ARCHIVE
            || descriptor_stamp.len() > META_LIMIT
        {
            return Err(bad());
        }
        let mut raw = Vec::new();
        (&mut descriptor)
            .take(META_LIMIT + 1)
            .read_to_end(&mut raw)?;
        if raw.len() as u64 != descriptor_stamp.len()
            || !same(&descriptor_stamp, &descriptor.metadata()?)
        {
            return Err(bad());
        }
        let v = strict_json::parse(&raw).map_err(|_| bad())?;
        if v["version"] != VERSION
            || v["arch"] != a
            || v["size"].as_u64() != Some(archive_stamp.len())
        {
            return Err(bad());
        }
        let digest = v["sha256"].as_str().and_then(sha).ok_or_else(bad)?;
        // The fixture only admits the compiled synthetic descriptor/size,
        // before any archive body read. Other local cache packages are out
        // of scope even when they have valid metadata.
        if expected.is_some_and(|e| e.size != archive_stamp.len() || e.digest != digest) {
            return Err(bad());
        }
        let this = Self {
            state,
            root,
            root_id: id(&m),
            cache,
            paseo,
            archive,
            descriptor,
            archive_stamp,
            descriptor_stamp,
            arch,
            digest,
        };
        this.verify(at)?;
        let mut hash = Sha256::new();
        let mut offset = 0;
        let mut chunk = vec![0; ARCHIVE_CHUNK];
        while offset < this.size() {
            let n = this.read_checked(offset, &mut chunk, at)?;
            if n == 0 {
                return Err(bad());
            }
            hash.update(&chunk[..n]);
            offset += n as u64;
        }
        let actual: [u8; 32] = hash.finalize().into();
        if actual != this.digest {
            return Err(bad());
        }
        this.verify_eof(at)?;
        Ok(this)
    }
    fn size(&self) -> u64 {
        self.archive_stamp.len()
    }
    fn verify(&self, at: Instant) -> io::Result<()> {
        deadline(at)?;
        self.state.verify().map_err(|_| bad())?;
        let (_, bundle, desc) = self.arch.names();
        let root = self.root.metadata()?;
        if !private(&root, true)
            || id(&root) != self.root_id
            || id(&fs::symlink_metadata(self.state.path())?) != self.root_id
        {
            return Err(bad());
        }
        let cache = open(&self.root, c"cache", true)?;
        let paseo = open(&cache, c"paseo", true)?;
        if id(&cache.metadata()?) != id(&self.cache.metadata()?)
            || id(&paseo.metadata()?) != id(&self.paseo.metadata()?)
            || !same(&self.archive_stamp, &self.archive.metadata()?)
            || !same(&self.descriptor_stamp, &self.descriptor.metadata()?)
            || !same(
                &self.archive_stamp,
                &open(&paseo, bundle, false)?.metadata()?,
            )
            || !same(
                &self.descriptor_stamp,
                &open(&paseo, desc, false)?.metadata()?,
            )
        {
            return Err(bad());
        }
        self.state.verify().map_err(|_| bad())?;
        if id(&fs::symlink_metadata(self.state.path())?) != self.root_id {
            return Err(bad());
        }
        deadline(at)
    }
    fn read_checked(&self, offset: u64, buf: &mut [u8], at: Instant) -> io::Result<usize> {
        if buf.is_empty() || buf.len() > ARCHIVE_CHUNK || offset >= self.size() {
            return Err(bad());
        }
        self.verify(at)?;
        let max = (self.size() - offset).min(buf.len() as u64) as usize;
        let n = loop {
            deadline(at)?;
            match self.archive.read_at(&mut buf[..max], offset) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        // Any observed replacement or mutation invalidates this chunk
        // before it is returned for transfer. OS regular-file I/O itself
        // cannot be preempted by this deadline.
        self.verify(at)?;
        if n == 0 {
            return Err(bad());
        }
        Ok(n)
    }
    fn verify_eof(&self, at: Instant) -> io::Result<()> {
        self.verify(at)?;
        if self.archive.read_at(&mut [0; 1], self.size())? != 0 {
            return Err(bad());
        }
        self.verify(at)
    }
    pub(crate) fn stream(self, at: Instant) -> io::Result<ArchiveStream> {
        self.verify(at)?;
        Ok(ArchiveStream {
            source: self,
            offset: 0,
            hash: Sha256::new(),
        })
    }
}
/// One consuming stream, no Clone, seek, alternate source or replay.
pub(crate) struct ArchiveStream {
    source: PinnedArchive,
    offset: u64,
    hash: Sha256,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ArchiveBytes {
    pub size: u64,
    pub digest: [u8; 32],
}
impl ArchiveStream {
    pub(crate) fn size(&self) -> u64 {
        self.source.size()
    }
    pub(crate) fn complete_read(&self) -> bool {
        self.offset == self.size()
    }
    pub(crate) fn verify(&self, at: Instant) -> io::Result<()> {
        self.source.verify(at)
    }
    pub(crate) fn read_chunk(&mut self, buf: &mut [u8], at: Instant) -> io::Result<usize> {
        if self.complete_read() {
            self.verify(at)?;
            return Ok(0);
        }
        let n = self.source.read_checked(self.offset, buf, at)?;
        self.hash.update(&buf[..n]);
        self.offset += n as u64;
        Ok(n)
    }
    /// Exact preflight digest and EOF after all chunks. Receipt certifies
    /// local archive bytes, never remote extraction, install, or policy.
    #[cfg(test)]
    pub(crate) fn finish(self, at: Instant) -> io::Result<ArchiveBytes> {
        self.finish_pinned(at).map(|p| p.bytes)
    }
    pub(crate) fn finish_pinned(self, at: Instant) -> io::Result<CompletedArchive> {
        if !self.complete_read() {
            return Err(bad());
        }
        let size = self.source.size();
        let digest: [u8; 32] = self.hash.finalize().into();
        if digest != self.source.digest {
            return Err(bad());
        }
        self.source.verify_eof(at)?;
        Ok(CompletedArchive {
            bytes: ArchiveBytes { size, digest },
            source: self.source,
        })
    }
}
/// Keep original source descriptors alive through the remote checksum ack;
/// exact source and receipt must still match at the final decision point.
pub(crate) struct CompletedArchive {
    bytes: ArchiveBytes,
    source: PinnedArchive,
}
impl CompletedArchive {
    pub(crate) fn verify(&self, at: Instant) -> io::Result<ArchiveBytes> {
        self.source.verify_eof(at)?;
        Ok(self.bytes)
    }
}
#[cfg(test)]
#[path = "pinned_archive_tests.rs"]
pub(crate) mod tests;
