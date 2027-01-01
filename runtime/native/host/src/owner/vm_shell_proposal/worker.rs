//! One pinned per-generation stream, sequential bounded proposal frames.
//! The reader never owns an Inbox, project authority or owner credential.
//! The owner joins the read, revalidates the live witness and commits on
//! the owner thread. Guest open/close is NOT the Unix stream boundary.
use super::{Attached, Endpoint, Inbox, DENIED, FRAME, SCOPES, SEEN};
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    os::unix::{io::AsRawFd, net::UnixStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(3);
const CANCEL_POLL_MS: i32 = 20;

struct Frame {
    socket: UnixStream,
    data: Vec<u8>,
}
struct Worker {
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    join: Option<JoinHandle<Result<Frame>>>,
}
impl Worker {
    fn start(socket: UnixStream, deadline: Instant) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let join = thread::Builder::new()
            .name("vm-proposal-read".into())
            .spawn(move || {
                let mut stream = socket;
                let mut length = [0; 4];
                read_exact(&mut stream, &mut length, &flag, deadline)?;
                let n = u32::from_be_bytes(length) as usize;
                if n == 0 || n > FRAME {
                    return Err(Error::Invalid);
                }
                let mut data = vec![0; n];
                read_exact(&mut stream, &mut data, &flag, deadline)?;
                Ok(Frame {
                    socket: stream,
                    data,
                })
            })?;
        Ok(Self {
            cancel,
            deadline,
            join: Some(join),
        })
    }
    fn join(&mut self) -> Result<Frame> {
        self.join.take().ok_or(DENIED)?.join().map_err(|_| DENIED)?
    }
    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        // I/O is nonblocking; poll sleeps at most CANCEL_POLL_MS before
        // checking cancellation. Never detach a stale generation reader.
        if self.join.is_some() {
            let _ = self.join();
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop()
    }
}
fn read_exact(
    socket: &mut UnixStream,
    mut buf: &mut [u8],
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<()> {
    while !buf.is_empty() {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(DENIED);
        }
        match socket.read(buf) {
            Ok(0) => return Err(DENIED),
            Ok(n) => buf = &mut buf[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let mut fd = libc::pollfd {
                    fd: socket.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let remaining = deadline.saturating_duration_since(Instant::now());
                let ms = (remaining.as_millis().min(CANCEL_POLL_MS as u128) as i32).max(1);
                let rc = unsafe { libc::poll(&mut fd, 1, ms) };
                if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return Err(io::Error::last_os_error().into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(DENIED);
    }
    Ok(())
}
/// True means readable bytes; false means connected but idle. EOF is an
/// error, not the end of a guest request. No read consumes a second frame.
fn pending_bytes(socket: &UnixStream) -> Result<bool> {
    let mut byte = 0u8;
    let n = unsafe {
        libc::recv(
            socket.as_raw_fd(),
            (&mut byte as *mut u8).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    if n == 1 {
        Ok(true)
    } else if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(DENIED)
    }
}
fn no_pipeline(socket: &UnixStream) -> Result<()> {
    if pending_bytes(socket)? {
        Err(DENIED)
    } else {
        Ok(())
    }
}

/// Outer sequencing envelope. First frame explicitly uses null. Each later
/// frame echoes only the preceding receipt's random ordering nonce, so a
/// valid next frame cannot be pipelined before that receipt. The nonce is
/// NOT a credential or identity. It exists only on this bound stream.
fn unwrap_frame(raw: &[u8], sequence: Option<&str>) -> Result<Vec<u8>> {
    let v = crate::strict_json::parse(raw).map_err(|_| Error::Invalid)?;
    let fields = v.as_object().ok_or(Error::Invalid)?;
    if fields.len() != 2
        || !fields.contains_key("sequence")
        || !fields.contains_key("request")
        || fields["sequence"] != json!(sequence)
        || !fields["request"].is_object()
    {
        return Err(Error::Invalid);
    }
    serde_json::to_vec(&fields["request"]).map_err(|_| Error::Invalid)
}
fn write_ack(socket: &mut UnixStream, receipt: &Value, sequence: &str) -> Result<()> {
    let id = receipt["request_id"].as_str().ok_or(Error::Invalid)?;
    if !crate::projects::hex_lower(id, 32, 32)
        || !crate::projects::hex_lower(sequence, 32, 32)
        || !match receipt["status"].as_str() {
            Some(status @ ("queued-not-executed" | "awaiting-owner" | "unavailable")) => {
                *receipt == json!({"status":status,"request_id":id,"execution_supported":false})
            }
            Some("owner-result") => receipt["outcome"].as_str().is_some_and(|o| {
                super::owner_reply(id, o, receipt["owner_text"].as_str())
                    .as_ref()
                    .ok()
                    == Some(receipt)
            }),
            _ => false,
        }
    {
        return Err(Error::Invalid);
    }
    let raw = serde_json::to_vec(&json!({"sequence":sequence,"receipt":receipt}))
        .map_err(|_| Error::Invalid)?;
    let limit = if receipt["status"] == "owner-result" { super::OWNER_REPLY_FRAME } else { 512 };
    if raw.len() > limit {
        return Err(Error::Invalid);
    }
    socket.write_all(&(raw.len() as u32).to_be_bytes())?;
    socket.write_all(&raw)?;
    Ok(())
}

enum Phase {
    Idle(UnixStream),
    Reading(Worker),
}
struct Stream {
    phase: Phase,
    sequence: Option<String>,
    issued: BTreeSet<String>,
}
/// The owner owns exactly one Workers instance alongside Inbox. Bounded by
/// the number of scopes, never spawns another reader for an active endpoint.
/// The owner schedules tick calls; an idle stream has no worker, timer,
/// background polling or read deadline until bytes first become readable.
/// No listener, guest route, or QEMU configuration is provided here.
#[derive(Default)]
pub(in crate::owner) struct Workers(BTreeMap<Endpoint, Stream>);
impl Workers {
    pub(in crate::owner) fn begin(
        &mut self,
        inbox: &mut Inbox,
        endpoint: &Endpoint,
        current: &Attached,
        socket: UnixStream,
    ) -> Result<()> {
        if self.0.len() >= SCOPES || self.0.contains_key(endpoint) {
            return Err(DENIED);
        }
        inbox.checked(endpoint, Some(current))?;
        let start = (|| {
            crate::qmp_registry::ordinary_console::peer(&socket, current.pid)?;
            socket.set_nonblocking(true)?;
            Ok(())
        })();
        if let Err(e) = start {
            inbox.revoke(endpoint);
            return Err(e);
        }
        self.0.insert(
            endpoint.clone(),
            Stream {
                phase: Phase::Idle(socket),
                sequence: None,
                issued: BTreeSet::new(),
            },
        );
        Ok(())
    }

    /// The owner ticks its pinned stream. A trusted owner closure obtains a
    /// fresh witness synchronously under its exact LivePool guard only after
    /// a complete read. No guest-side call or socket task may mint it.
    /// True means one frame committed and received its receipt; false means
    /// idle/reading. Any error closes the entire stream and retires the scope.
    pub(in crate::owner) fn poll(
        &mut self,
        inbox: &mut Inbox,
        endpoint: &Endpoint,
        current: impl FnOnce(&UnixStream) -> Result<Attached>,
    ) -> Result<bool> {
        self.poll_window(inbox, endpoint, current, WINDOW)
    }
    fn poll_window(
        &mut self,
        inbox: &mut Inbox,
        endpoint: &Endpoint,
        current: impl FnOnce(&UnixStream) -> Result<Attached>,
        window: Duration,
    ) -> Result<bool> {
        let Stream {
            phase,
            sequence,
            mut issued,
        } = self.0.remove(endpoint).ok_or(DENIED)?;
        if !inbox.0.contains_key(endpoint) {
            // Owner revoked the scope independently of its idle stream.
            return Err(DENIED);
        }
        // Removing the stream locally ensures any failure drops and joins
        // its reader before the owner can try another endpoint operation.
        let result = (|| -> Result<(Stream, bool)> {
            match phase {
                Phase::Idle(socket) => {
                    if !pending_bytes(&socket)? {
                        return Ok((
                            Stream {
                                phase: Phase::Idle(socket),
                                sequence,
                                issued,
                            },
                            false,
                        ));
                    }
                    let worker = Worker::start(socket, Instant::now() + window)?;
                    Ok((
                        Stream {
                            phase: Phase::Reading(worker),
                            sequence,
                            issued,
                        },
                        false,
                    ))
                }
                Phase::Reading(mut w) => {
                    if Instant::now() >= w.deadline {
                        return Err(DENIED);
                    }
                    if !w.join.as_ref().is_some_and(|j| j.is_finished()) {
                        return Ok((
                            Stream {
                                phase: Phase::Reading(w),
                                sequence,
                                issued,
                            },
                            false,
                        ));
                    }
                    let mut frame = w.join()?;
                    no_pipeline(&frame.socket)?;
                    let request = unwrap_frame(&frame.data, sequence.as_deref())?;
                    let fresh = current(&frame.socket)?;
                    crate::qmp_registry::ordinary_console::peer(&frame.socket, fresh.pid)?;
                    if Instant::now() >= w.deadline {
                        return Err(DENIED);
                    }
                    no_pipeline(&frame.socket)?;
                    if issued.len() >= SEEN * 9 {
                        return Err(DENIED);
                    }
                    let next = crate::toolchain_registry::nonce()?;
                    if !issued.insert(next.clone()) {
                        return Err(DENIED);
                    }
                    let receipt = inbox.exchange(endpoint, &fresh, &request)?;
                    // Nonblocking one receipt attempt. Partial/failed delivery
                    // is uncertain and retires scope, never auto-retries.
                    write_ack(&mut frame.socket, &receipt, &next)?;
                    Ok((
                        Stream {
                            phase: Phase::Idle(frame.socket),
                            sequence: Some(next),
                            issued,
                        },
                        true,
                    ))
                }
            }
        })();
        match result {
            Ok((next, done)) => {
                self.0.insert(endpoint.clone(), next);
                Ok(done)
            }
            Err(e) => {
                inbox.revoke(endpoint);
                Err(e)
            }
        }
    }
    pub(in crate::owner) fn retire(&mut self, inbox: &mut Inbox, endpoint: &Endpoint) {
        // Fence the authority BEFORE joining the cancelled reader.
        inbox.revoke(endpoint);
        self.0.remove(endpoint);
    }
    pub(in crate::owner) fn retire_all(&mut self, inbox: &mut Inbox) {
        inbox.retain_current(&[]);
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{current, pair, request, send, wire};
    use super::*;
    use std::io::Write;

    fn fixture() -> (Inbox, Endpoint, Attached, Workers) {
        let mut c = current();
        c.pid = std::process::id(); // socketpair peer is this test process
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        (inbox, e, c, Workers::default())
    }
    fn envelope(i: usize, sequence: Option<&str>) -> Vec<u8> {
        wire(&json!({"sequence":sequence,"request":request(i)}))
    }
    fn wait(w: &mut Workers, i: &mut Inbox, e: &Endpoint, c: &Attached) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if w.poll(i, e, |_| Ok(c.clone()))? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(2));
        }
        Err(DENIED)
    }
    fn ack(guest: &mut UnixStream, n: usize) -> String {
        let got = crate::strict_json::parse(&super::super::read_frame(guest).unwrap()).unwrap();
        assert_eq!(
            got["receipt"],
            json!({"status":"queued-not-executed","request_id":format!("{n:032x}"),"execution_supported":false})
        );
        let s = got["sequence"].as_str().unwrap();
        assert!(crate::projects::hex_lower(s, 32, 32));
        s.to_owned()
    }
    #[test]
    fn vm_proposal_worker_persistent_roundtrip_idle_and_single_reader() {
        let (mut inbox, e, c, mut w) = fixture();
        let (mut guest, host) = pair();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        let (_other, host) = pair();
        assert!(w.begin(&mut inbox, &e, &c, host).is_err());
        assert!(!w
            .poll_window(
                &mut inbox,
                &e,
                |_| panic!("premature witness"),
                Duration::from_millis(1)
            )
            .unwrap());
        thread::sleep(Duration::from_millis(5));
        assert!(!w
            .poll_window(
                &mut inbox,
                &e,
                |_| panic!("idle deadline"),
                Duration::from_millis(1)
            )
            .unwrap());
        assert!(matches!(w.0.get(&e).unwrap().phase, Phase::Idle(_)));
        // No shutdown/half-close or reconnect after either request.
        send(&mut guest, &envelope(1, None));
        wait(&mut w, &mut inbox, &e, &c).unwrap();
        let seq = ack(&mut guest, 1);
        send(&mut guest, &envelope(2, Some(&seq)));
        wait(&mut w, &mut inbox, &e, &c).unwrap();
        assert_ne!(ack(&mut guest, 2), seq);
        assert_eq!(
            inbox.owner_view(&e, Some(&c)).unwrap()["requests"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(matches!(w.0.get(&e).unwrap().phase, Phase::Idle(_)));
        w.retire(&mut inbox, &e);
        assert!(w.0.is_empty());
    }
    #[test]
    fn vm_proposal_worker_rechecks_and_retires_stale() {
        let (mut inbox, e, c, mut w) = fixture();
        let (mut guest, host) = pair();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        send(&mut guest, &envelope(1, None));
        wait(&mut w, &mut inbox, &e, &c).unwrap();
        let seq = ack(&mut guest, 1);
        send(&mut guest, &envelope(2, Some(&seq)));
        let mut changed = c.clone();
        changed.generation += 1;
        assert!(wait(&mut w, &mut inbox, &e, &changed).is_err());
        assert!(inbox.owner_view(&e, Some(&c)).is_err());
        assert!(super::super::read_frame(&mut guest).is_err());
    }
    #[test]
    fn vm_proposal_worker_absolute_deadline_and_join() {
        let (mut inbox, e, c, mut w) = fixture();
        let (mut guest, host) = pair();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        guest.write_all(&[0, 0]).unwrap(); // partial prefix; no rolling timeout
        let start = Instant::now();
        assert!(!w
            .poll_window(
                &mut inbox,
                &e,
                |_| panic!("premature"),
                Duration::from_millis(80)
            )
            .unwrap());
        assert!(wait(&mut w, &mut inbox, &e, &c).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(w.0.is_empty());
        assert!(inbox.owner_view(&e, Some(&c)).is_err());
        let e = inbox.bind(&c).unwrap();
        let (mut guest, host) = pair();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        guest.write_all(&[0]).unwrap();
        assert!(!w.poll(&mut inbox, &e, |_| panic!("premature")).unwrap());
        w.retire_all(&mut inbox);
        assert!(w.0.is_empty());
        assert!(inbox.owner_view(&e, Some(&c)).is_err());
    }
    #[test]
    fn vm_proposal_worker_peer_and_extra_frames_fail_closed() {
        let (mut inbox, e, c, mut w) = fixture();
        let mut bad = c.clone();
        bad.pid += 1;
        inbox.revoke(&e);
        let b = inbox.bind(&bad).unwrap();
        let (_wrong_peer, host) = pair();
        assert!(w.begin(&mut inbox, &b, &bad, host).is_err());
        assert!(inbox.owner_view(&b, Some(&bad)).is_err());
        let e = inbox.bind(&c).unwrap();
        let (mut guest, host) = pair();
        let body = envelope(1, None);
        let mut both = Vec::new();
        send_bytes(&mut both, &body);
        send_bytes(&mut both, &body);
        guest.write_all(&both).unwrap();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        assert!(wait(&mut w, &mut inbox, &e, &c).is_err());
        assert!(inbox.owner_view(&e, Some(&c)).is_err());
    }
    #[test]
    fn vm_proposal_worker_late_pipeline_and_replay_retire() {
        for same_id in [false, true] {
            let (mut inbox, e, c, mut w) = fixture();
            let (mut guest, host) = pair();
            w.begin(&mut inbox, &e, &c, host).unwrap();
            send(&mut guest, &envelope(1, None));
            wait(&mut w, &mut inbox, &e, &c).unwrap();
            let seq = ack(&mut guest, 1);
            // Old/null sequence is rejected even if delayed bytes arrive
            // after receipt. A fresh sequence cannot override ID replay.
            let body = if same_id {
                envelope(1, Some(&seq))
            } else {
                envelope(2, None)
            };
            send(&mut guest, &body);
            assert!(wait(&mut w, &mut inbox, &e, &c).is_err());
            assert!(inbox.owner_view(&e, Some(&c)).is_err());
            assert!(w.0.is_empty());
        }
    }
    #[test]
    fn vm_proposal_worker_exact_envelope_and_idle_revocation() {
        let wire = envelope(1, None);
        assert!(unwrap_frame(&wire, None).is_ok());
        let mut bad = crate::strict_json::parse(&wire).unwrap();
        bad["project"] = json!("fake");
        assert!(unwrap_frame(&super::super::tests::wire(&bad), None).is_err());
        assert!(unwrap_frame(br#"{"sequence":null,"sequence":null,"request":{}}"#, None).is_err());
        assert!(unwrap_frame(br#"{"request":{}}"#, None).is_err());
        let (mut inbox, e, c, mut w) = fixture();
        let (_guest, host) = pair();
        w.begin(&mut inbox, &e, &c, host).unwrap();
        inbox.revoke(&e);
        assert!(w.poll(&mut inbox, &e, |_| panic!("revoked")).is_err());
        assert!(w.0.is_empty());
    }
    #[test]
    fn vm_proposal_worker_global_bound_and_transport_loss() {
        let (_, _, c, _) = fixture();
        let mut inbox = Inbox::default();
        let mut w = Workers::default();
        let mut peers = Vec::new();
        for n in 0..SCOPES {
            let mut attached = c.clone();
            attached.vm = format!("lyra-qemu-test-{n}");
            let e = inbox.bind(&attached).unwrap();
            let (guest, host) = pair();
            w.begin(&mut inbox, &e, &attached, host).unwrap();
            peers.push((guest, e, attached));
        }
        let mut other = c.clone();
        other.vm = "lyra-qemu-limit".into();
        assert!(inbox.bind(&other).is_err());
        assert_eq!(w.0.len(), SCOPES);
        let (guest, e, attached) = peers.remove(0);
        drop(guest);
        assert!(wait(&mut w, &mut inbox, &e, &attached).is_err());
        assert!(inbox.owner_view(&e, Some(&attached)).is_err());
        assert_eq!(w.0.len(), SCOPES - 1);
        w.retire_all(&mut inbox);
        assert!(w.0.is_empty());
        for (_, e, attached) in peers {
            assert!(inbox.owner_view(&e, Some(&attached)).is_err());
        }
    }
    fn send_bytes(out: &mut Vec<u8>, body: &[u8]) {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    }
}
