//! Staged dynamic additive raw mounts only. A trusted owner supplies the
//! current generation, exact approved mount authority and one checkout
//! permit. No guest frame can select a new path or policy. Reuses the
//! existing FixtureFileServer Mount/namespace/handle/commit machinery.
//! Ordinary projected/mapped/skill shares are deliberately unsupported.
//! Only this staged service supports optional per-mount retirement.
use super::{err, invalid, stale, wire, ContentPolicy, FixtureFileServer, FixtureSpec, Mount};
use std::{
    collections::{BTreeSet, HashSet},
    io,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::Duration,
};

#[path = "dynamic_revocation.rs"]
mod revocation;
use revocation::RevocableSlots;

/// Exact privately retained owner authorization identity. Paths are never
/// serialized as a guest catalog row or accepted from a FUSE packet.
#[derive(Clone, Eq, PartialEq)]
pub struct RawIdentity {
    pub key: [u8; 16],
    pub name: String,
    pub root: PathBuf,
    pub identity: (u64, u64),
    pub rules: u8,
    pub writable: bool,
}
impl RawIdentity {
    fn from_spec(spec: &FixtureSpec) -> io::Result<Self> {
        if spec.policy != ContentPolicy::DisposableRaw {
            return Err(err(libc::EOPNOTSUPP));
        }
        Ok(Self {
            key: spec.key,
            name: spec.validate()?,
            root: spec.root.clone(),
            identity: spec.identity,
            rules: spec.rules,
            writable: spec.writable,
        })
    }
}

/// Trusted owner runtime input, not a guest wire operation. Generation and
/// observed base keys come from the current owning VM's boot evidence; the
/// host authority must verify them before producing its exact permit.
pub struct RawAttachRequest {
    pub generation: [u8; 16],
    pub key: [u8; 16],
    pub verified_base: BTreeSet<[u8; 16]>,
}
pub struct RawAddition<P> {
    pub spec: FixtureSpec,
    pub permit: P,
}

/// Host-specific exact registry and live mount receipt. This core module
/// never reads a generic registry path or invents a new checkout authority.
/// The authority is retained by the same catalog mutex for every operation.
/// commit must validate the exact prepared receipt and atomically update its
/// private attached view, returning Err *without publishing* on any failure.
pub struct RawRetirement<P> {
    pub rows: Vec<RawIdentity>,
    pub permit: P,
}
pub trait RawAuthority: Send + 'static {
    type Permit;
    type RetirementPermit;
    /// A complete verified optional-subset receipt; default remains strict
    /// all-or-nothing. Never turn a failed/missing registry into retirement.
    fn prepare_retirement(
        &self,
        current: &[RawIdentity],
    ) -> io::Result<Option<RawRetirement<Self::RetirementPermit>>> {
        self.verify(current)?;
        Ok(None)
    }
    fn commit_retirement(
        &mut self,
        _current: &[RawIdentity],
        _next: &[RawIdentity],
        _permit: Self::RetirementPermit,
    ) -> io::Result<()> {
        Err(stale())
    }
    fn verify(&self, current: &[RawIdentity]) -> io::Result<()>;
    fn prepare(
        &self,
        current: &[RawIdentity],
        request: &RawAttachRequest,
    ) -> io::Result<Option<RawAddition<Self::Permit>>>;
    fn commit(
        &mut self,
        current: &[RawIdentity],
        next: &RawIdentity,
        permit: Self::Permit,
    ) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attachment {
    Added,
    AlreadyAttached,
}
fn catalog_with_skill(rows: &[RawIdentity], skill_after: Option<usize>) -> io::Result<Vec<u8>> {
    if rows.is_empty()
        || rows.len() + usize::from(skill_after.is_some()) > 128
        || skill_after.is_some_and(|n| n == 0 || n > rows.len())
    {
        return Err(invalid());
    }
    let mut keys = HashSet::new();
    let mut names = HashSet::new();
    let mut roots = HashSet::new();
    let mut serialized = Vec::new();
    for row in rows {
        if !keys.insert(row.key)
            || !names.insert(row.name.to_ascii_lowercase())
            || !roots.insert(row.identity)
            || row.name.is_empty()
            || row.name.len() > 255
            || matches!(row.name.as_str(), "." | "..")
            || row.name.eq_ignore_ascii_case(".lyra-skills")
            || row.key == *b"0000000000000001"
            || !row
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || !row
                .key
                .iter()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || row.rules & !7 != 0
        {
            return Err(invalid());
        }
        // Exactly the existing ASCII-only raw fixture catalog encoding.
        let key = std::str::from_utf8(&row.key).map_err(|_| invalid())?;
        serialized.push(format!(
            r#"{{"key":"{key}","name":"{}","writable":{}}}"#,
            row.name, row.writable
        ));
    }
    if let Some(after) = skill_after {
        serialized.insert(
            after,
            r#"{"key":"0000000000000001","name":".lyra-skills","writable":false}"#.into(),
        );
    }
    Ok(format!(
        r#"{{"username":"ubuntu","shares":[{}]}}"#,
        serialized.join(",")
    )
    .into_bytes())
}

#[cfg(test)]
fn catalog(rows: &[RawIdentity]) -> io::Result<Vec<u8>> {
    catalog_with_skill(rows, None)
}

struct Inner<A: RawAuthority> {
    slots: RevocableSlots,
    authority: A,
    closed: bool,
}
impl<A: RawAuthority> Inner<A> {
    fn action(&mut self, request: &RawAttachRequest) -> io::Result<Attachment> {
        self.verify()?;
        let Some(prepared) = self.authority.prepare(self.slots.active(), request)? else {
            // Idempotence only for a currently attached key, never for a
            // retired key or an uncertain publication.
            if !self.slots.active().iter().any(|r| r.key == request.key) {
                return Err(stale());
            }
            self.verify()?;
            if !self.slots.active().iter().any(|r| r.key == request.key) {
                return Err(stale());
            }
            return Ok(Attachment::AlreadyAttached);
        };
        let addition = self.slots.prepare_append(prepared.spec)?;
        if addition.row().key != request.key {
            return Err(invalid());
        }
        self.verify()?;
        // Exact prepared owner receipt; no new grant from guest data. The
        // table already reserved capacity and prospective marked catalog.
        self.authority
            .commit(self.slots.active(), addition.row(), prepared.permit)?;
        if let Err(e) = self.slots.publish_append(addition) {
            self.closed = true;
            return Err(e);
        }
        Ok(Attachment::Added)
    }
    fn verify(&mut self) -> io::Result<()> {
        if self.closed {
            return Err(stale());
        }
        let result = (|| {
            if let Some(retirement) = self.authority.prepare_retirement(self.slots.active())? {
                let plan = self
                    .slots
                    .prepare_retirement(&retirement.rows)?
                    .ok_or_else(stale)?;
                self.authority.commit_retirement(
                    self.slots.active(),
                    plan.rows(),
                    retirement.permit,
                )?;
                self.slots.publish_retirement(plan)?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.closed = true;
        }
        result
    }
    fn reset(&mut self) -> io::Result<()> {
        // Never flush pending edits on stale authorization or transport loss.
        self.slots.reset()
    }
}
fn lock<A: RawAuthority>(state: &Mutex<Inner<A>>) -> io::Result<MutexGuard<'_, Inner<A>>> {
    state.lock().map_err(|_| err(libc::EIO))
}

/// One private raw catalog per isolated generation, no SDK/VM access or
/// shared global guest mount registry. Initial base and attached namespace
/// are owned by the same worker throughout catalog additions.
pub struct DynamicRawServer<A: RawAuthority> {
    inner: Arc<Mutex<Inner<A>>>,
}
impl<A: RawAuthority> DynamicRawServer<A> {
    pub fn new(specs: Vec<FixtureSpec>, authority: A) -> io::Result<Self> {
        Self::new_with_skill(specs, authority, None)
    }
    /// Explicit separately admitted reserved read-only fixture mount.
    /// No guest frame can construct or retire this capability.
    pub fn new_with_skill(
        specs: Vec<FixtureSpec>,
        authority: A,
        skill: Option<crate::skill_view::SkillView>,
    ) -> io::Result<Self> {
        let rows = specs
            .iter()
            .map(RawIdentity::from_spec)
            .collect::<io::Result<Vec<_>>>()?;
        authority.verify(&rows)?;
        let slots = RevocableSlots::new_with_skill(specs, skill)?;
        authority.verify(&rows)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                slots,
                authority,
                closed: false,
            })),
        })
    }
    pub fn inspect<R>(&self, f: impl FnOnce(&A) -> R) -> io::Result<R> {
        let mut state = lock(&self.inner)?;
        state.verify()?;
        Ok(f(&state.authority))
    }
    pub fn start(self, stream: UnixStream) -> io::Result<DynamicRawWorker<A>> {
        let stop = stream.try_clone()?;
        // Interrupt bounded response output on blocked/nonreading peer; no
        // catalog mutex is held across any guest socket I/O.
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let inner = self.inner.clone();
        let worker = thread::Builder::new()
            .name("dynamic-raw-fixture".into())
            .spawn(move || serve(inner, stream))?;
        Ok(DynamicRawWorker {
            inner: self.inner,
            stop: Some(stop),
            worker: Some(worker),
        })
    }
}
fn serve<A: RawAuthority>(state: Arc<Mutex<Inner<A>>>, mut stream: UnixStream) -> io::Result<()> {
    let result = (|| -> io::Result<()> {
        let mut packet = vec![0; wire::LIMIT];
        let mut key = [0; 16];
        loop {
            let keys = {
                let mut s = lock(&state)?;
                s.verify()?;
                s.slots.keys().to_vec()
            };
            // Snapshot keys before blocking read. Additions only append; retired
            // keys remain tombstones for this generation.
            // never remap an old slot; guest learns a new key through a
            // subsequent catalog refresh. Unknown early key fails closed.
            let req = wire::read(&mut stream, &mut key, &mut packet, &keys)?;
            let response = {
                let mut s = lock(&state)?;
                s.verify()?;
                match req {
                    wire::Request::Catalog(refresh) => {
                        if !refresh {
                            s.reset()?;
                        }
                        s.verify()?;
                        s.slots.catalog()?.to_vec()
                    }
                    wire::Request::Packet { size, mount } => {
                        let reply = s.slots.request(mount, &key, &mut packet, size)?;
                        // Recheck attached authority after the operation as
                        // well. An observed per-mount retirement suppresses
                        // any result data and returns a bounded FUSE error.
                        // Already admitted external writes cannot roll back.
                        s.verify()?;
                        let n = s.slots.finish(reply, &mut packet)?;
                        packet[..n].to_vec()
                    }
                }
            };
            wire::send(&mut stream, &response)?;
        }
    })();
    let reset = lock(&state).and_then(|mut s| {
        let stale_authority = s.closed;
        s.closed = true;
        s.reset()?;
        Ok(stale_authority)
    });
    let _ = stream.shutdown(std::net::Shutdown::Both);
    // Stale authorization closes the resource intentionally. Preserve
    // any actual dirty-handle reset failure, not the expected revocation
    // as an uncertain resource cleanup; sticky closed state remains.
    if reset? {
        Ok(())
    } else {
        result
    }
}
pub struct DynamicRawWorker<A: RawAuthority> {
    inner: Arc<Mutex<Inner<A>>>,
    stop: Option<UnixStream>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl<A: RawAuthority> DynamicRawWorker<A> {
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
            || lock(&self.inner).map(|s| s.closed).unwrap_or(true)
    }
    /// Read-only attached authority view for the same owner generation.
    pub fn inspect<R>(&self, f: impl FnOnce(&A) -> R) -> io::Result<R> {
        let mut state = lock(&self.inner)?;
        let result = state.verify().map(|_| f(&state.authority));
        let closed = state.closed;
        drop(state);
        if closed {
            if let Some(stop) = &self.stop {
                let _ = stop.shutdown(std::net::Shutdown::Both);
            }
        }
        result
    }
    /// Current live owner heartbeat: valid optional retirement discards only
    /// that mount; uncertain/global stale authority still closes transport.
    pub fn verify_now(&self) -> io::Result<()> {
        let mut state = lock(&self.inner)?;
        let result = state.verify();
        let closed = state.closed;
        drop(state);
        if closed {
            if let Some(stop) = &self.stop {
                let _ = stop.shutdown(std::net::Shutdown::Both);
            }
        }
        result
    }
    pub fn attach(&self, request: &RawAttachRequest) -> io::Result<Attachment> {
        let mut state = lock(&self.inner)?;
        let result = state.action(request);
        // Any uncertain/global stale authority is fatal. A merely stale
        // unconsumed receipt or disallowed request leaves existing valid
        // catalog untouched; no retry or grant from guest data.
        if result.is_err() {
            let _ = state.verify();
        }
        let closed = state.closed;
        drop(state);
        if closed {
            if let Some(stop) = &self.stop {
                let _ = stop.shutdown(std::net::Shutdown::Both);
            }
        }
        result
    }
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.shutdown(std::net::Shutdown::Both);
        }
        if let Some(worker) = self.worker.take() {
            return worker.join().map_err(|_| err(libc::EIO))?;
        }
        Ok(())
    }
}
impl<A: RawAuthority> Drop for DynamicRawWorker<A> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
#[path = "dynamic_raw_tests.rs"]
mod tests;
