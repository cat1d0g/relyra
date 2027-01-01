// Fixed synthetic local SOCKS peers. Never resolve a name, connect upstream,
// accept arbitrary auth or relay arbitrary traffic. The only allowed target
// is a TEST-NET documentation address + fixed test port, consumed locally.
use super::{json, DirectSupervisor, Error, Network, ProfileId, Result, StateRoot};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub(crate) const TARGET: [u8; 6] = [198, 51, 100, 42, 0x10, 0x92]; // TCP 4242, TEST-NET-2
const LIMIT: usize = 8;
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    hold: AtomicBool,
    requests: AtomicUsize,
    closed: AtomicUsize,
}
struct Peer {
    port: u16,
    // Preserve the actual bound loopback socket even if the worker has
    // stopped or panicked. No other local listener may take over an
    // admitted profile port while any gateway retains this capability.
    reservation: TcpListener,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<Result<()>>>>,
    cleanup_failed: AtomicBool,
}
fn bad() -> Error {
    Error::Project("Synthetic local SOCKS peer unavailable")
}
fn fixture_io() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid synthetic peer exchange",
    )
}
fn read_exact(stream: &mut TcpStream, data: &mut [u8], s: &Shared) -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(3);
    let mut at = 0;
    while at < data.len() {
        if s.stop.load(Ordering::Acquire) || Instant::now() >= end {
            return Err(fixture_io());
        }
        match stream.read(&mut data[at..]) {
            Ok(0) => return Err(fixture_io()),
            Ok(n) => at += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn serve(mut stream: TcpStream, shared: Arc<Shared>, id: ProfileId) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut hello = [0; 3];
    read_exact(&mut stream, &mut hello, &shared)?;
    if hello != [5, 1, 0] {
        return Err(fixture_io());
    }
    stream.write_all(&[5, 0])?;
    let mut connect = [0; 10];
    read_exact(&mut stream, &mut connect, &shared)?;
    if connect[..4] != [5, 1, 0, 1] || connect[4..] != TARGET {
        stream.write_all(&[5, 2, 0, 1, 127, 0, 0, 1, 0, 0])?;
        return Ok(());
    }
    shared.requests.fetch_add(1, Ordering::AcqRel);
    let hold_end = Instant::now() + Duration::from_secs(4);
    while shared.hold.load(Ordering::Acquire) {
        if shared.stop.load(Ordering::Acquire) || Instant::now() >= hold_end {
            return Err(fixture_io());
        }
        thread::sleep(Duration::from_millis(10));
    }
    if id == ProfileId::Reject {
        stream.write_all(&[5, 5, 0, 1, 127, 0, 0, 1, 0, 0])?;
        return Ok(());
    }
    stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
    let byte = if id == ProfileId::Primary { b'A' } else { b'B' };
    stream.write_all(&[byte])?;
    // Only fixed one-byte synthetic witness exchanges. No upstream or
    // forwarding, no arbitrary payload echo. A held duplicate is revoked
    // by Gate::change; EOF observes actual socket shutdown.
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        if shared.stop.load(Ordering::Acquire) || Instant::now() >= end {
            return Ok(());
        }
        match stream.read(&mut [0u8; 1]) {
            Ok(0) => {
                shared.closed.fetch_add(1, Ordering::AcqRel);
                return Ok(());
            }
            Ok(1) => stream.write_all(&[byte])?,
            Ok(_) => unreachable!(),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e),
        }
    }
}
impl Peer {
    fn new(id: ProfileId) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let reservation = listener.try_clone()?;
        let shared = Arc::new(Shared::default());
        let run = shared.clone();
        let thread = thread::Builder::new()
            .name("native-fixture-socks".into())
            .spawn(move || -> Result<()> {
                let mut workers: Vec<JoinHandle<()>> = Vec::new();
                let result = (|| -> Result<()> {
                    while !run.stop.load(Ordering::Acquire) {
                        let mut at = 0;
                        while at < workers.len() {
                            if workers[at].is_finished() {
                                workers.swap_remove(at).join().map_err(|_| bad())?;
                            } else {
                                at += 1;
                            }
                        }
                        match listener.accept() {
                            Ok((stream, addr))
                                if addr.ip().is_loopback() && workers.len() < LIMIT =>
                            {
                                let s = run.clone();
                                workers.push(
                                    thread::Builder::new()
                                        .name("native-fixture-socks-client".into())
                                        .spawn(move || {
                                            let _ = serve(stream, s, id);
                                        })?,
                                );
                            }
                            Ok(_) => {}
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                                ) =>
                            {
                                thread::sleep(Duration::from_millis(10))
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                    Ok(())
                })();
                run.stop.store(true, Ordering::Release);
                let mut joined = Ok(());
                for worker in workers {
                    if worker.join().is_err() {
                        joined = Err(bad());
                    }
                }
                result.and(joined)
            })?;
        Ok(Self {
            port,
            reservation,
            shared,
            thread: Mutex::new(Some(thread)),
            cleanup_failed: AtomicBool::new(false),
        })
    }
    fn check(&self) -> Result<()> {
        if self.reservation.local_addr()?.port() != self.port
            || !self.reservation.local_addr()?.ip().is_loopback()
            || self.shared.stop.load(Ordering::Acquire)
            || self
                .thread
                .lock()
                .map_err(|_| bad())?
                .as_ref()
                .is_none_or(|t| t.is_finished())
        {
            return Err(bad());
        }
        Ok(())
    }
    fn close(&self) -> Result<()> {
        self.shared.stop.store(true, Ordering::Release);
        let mut slot = self.thread.lock().map_err(|_| bad())?;
        if let Some(thread) = slot.take() {
            self.cleanup_failed.store(true, Ordering::Release);
            thread.join().map_err(|_| bad())??;
            self.cleanup_failed.store(false, Ordering::Release);
        }
        if self.cleanup_failed.load(Ordering::Acquire) {
            Err(bad())
        } else {
            Ok(())
        }
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// The only profile authority in explicit synthetic fixture: three
/// internally created/retained loopback listener capabilities, no API to
/// construct an arbitrary SOCKS destination.
pub(crate) struct FixtureProfiles {
    state: Arc<StateRoot>,
    primary: Peer,
    secondary: Peer,
    reject: Peer,
}
impl FixtureProfiles {
    pub(crate) fn for_owner(guard: &DirectSupervisor, state: Arc<StateRoot>) -> Result<Arc<Self>> {
        guard.verify(&state)?;
        Self::new(state)
    }
    fn new(state: Arc<StateRoot>) -> Result<Arc<Self>> {
        state.verify()?;
        Ok(Arc::new(Self {
            state,
            primary: Peer::new(ProfileId::Primary)?,
            secondary: Peer::new(ProfileId::Secondary)?,
            reject: Peer::new(ProfileId::Reject)?,
        }))
    }
    fn peer(&self, id: ProfileId) -> &Peer {
        match id {
            ProfileId::Primary => &self.primary,
            ProfileId::Secondary => &self.secondary,
            ProfileId::Reject => &self.reject,
        }
    }
    pub(crate) fn network(&self, id: ProfileId) -> Result<Network> {
        let peer = self.peer(id);
        peer.check()?;
        Network::requested(json!({"socks5":format!("127.0.0.1:{}",peer.port)}))
    }
    pub(crate) fn id_for(&self, network: &Network) -> Result<ProfileId> {
        for id in [ProfileId::Primary, ProfileId::Secondary, ProfileId::Reject] {
            if self.network(id)? == *network {
                return Ok(id);
            }
        }
        Err(Error::Project(
            "Only retained synthetic loopback SOCKS profiles are allowed",
        ))
    }
    pub(in crate::qmp_registry) fn same_state(&self, state: &Arc<StateRoot>) -> bool {
        Arc::ptr_eq(&self.state, state)
    }
    pub(crate) fn close(&self) -> Result<()> {
        let a = self.primary.close();
        let b = self.secondary.close();
        let c = self.reject.close();
        a.and(b).and(c)
    }
    #[cfg(test)]
    pub(super) fn synthetic(state: Arc<StateRoot>) -> Result<Arc<Self>> {
        Self::new(state)
    }
    #[cfg(test)]
    pub(super) fn stop_worker_for_test(&self, id: ProfileId) -> u16 {
        let peer = self.peer(id);
        peer.shared.stop.store(true, Ordering::Release);
        peer.port
    }
    #[cfg(test)]
    pub(super) fn worker_stopped_for_test(&self, id: ProfileId) -> bool {
        self.peer(id)
            .thread
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|t| t.is_finished())
    }
    /// Synthetic-only exact target counters; no external address,
    /// credentials or arbitrary traffic contents.
    pub(crate) fn stats(&self, id: ProfileId) -> (usize, usize) {
        let s = &self.peer(id).shared;
        (
            s.requests.load(Ordering::Acquire),
            s.closed.load(Ordering::Acquire),
        )
    }
    #[cfg(test)]
    pub(super) fn hold(&self, id: ProfileId, hold: bool) {
        self.peer(id).shared.hold.store(hold, Ordering::Release);
    }
}
