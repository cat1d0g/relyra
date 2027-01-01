use super::super::{BrowserHeaders, OWNER_PATH};
use super::*;
use serde_json::json;
use std::{
    fs,
    io::{ErrorKind, Read},
    os::unix::{
        fs::DirBuilderExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
const NAME: &str = "lyra-qemu-test";
const TERMINAL: &str = "00112233445566778899aabbccddeeff";
const GENERATION: [u8; 16] = [1; 16];
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct Pair {
    dir: PathBuf,
    session: Arc<ConsoleSession>,
    peer: UnixStream,
}
impl Pair {
    fn new() -> Self {
        let dir = std::path::Path::new("/tmp").join(format!(
            "lyra-console-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::SeqCst)
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap();
        let session = Arc::new(ConsoleSession::connect(&path, Duration::from_secs(2)).unwrap());
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        Self { dir, session, peer }
    }
    fn exact(&mut self, data: &[u8]) {
        let mut got = vec![0; data.len()];
        self.peer.read_exact(&mut got).unwrap();
        assert_eq!(got, data);
    }
    fn no_data(&mut self) {
        assert!(matches!(
            self.peer.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::TimedOut | ErrorKind::WouldBlock
        ));
    }
}
impl Drop for Pair {
    fn drop(&mut self) {
        self.session.close();
        fs::remove_file(self.dir.join("s")).unwrap();
        fs::remove_dir(&self.dir).unwrap();
    }
}
fn local_gate() -> LocalGate {
    LocalGate::new(40001).unwrap()
}
fn permit(gate: &LocalGate) -> OwnerPermit {
    gate.owner(
        OWNER_PATH,
        &BrowserHeaders {
            host: Some(b"127.0.0.1:40001"),
            origin: Some(b"http://127.0.0.1:40001"),
            browser: Some(b"browser-test"),
            owner: Some(b"owner-test"),
        },
        b"browser-test",
        b"owner-test",
    )
    .unwrap()
}
fn data(text: &str) -> Value {
    json!({"operation":"qemu-console-input","name":NAME,"terminal":TERMINAL,"text":text})
}
fn request(text: &str) -> InputRequest {
    InputRequest::parse(&data(text)).unwrap()
}
fn current(pair: &Pair) -> CurrentConsole<'_, [u8; 16]> {
    CurrentConsole {
        name: NAME,
        terminal: TERMINAL,
        generation: &GENERATION,
        session: &pair.session,
        busy: false,
    }
}
fn make_gate(owner: &LocalGate, pair: &Pair) -> ConsoleInputGate<[u8; 16]> {
    ConsoleInputGate::new(
        owner.clone(),
        true,
        NAME.into(),
        TERMINAL.into(),
        GENERATION,
        pair.session.clone(),
    )
    .unwrap()
}
#[test]
fn exact_owner_schema_generation_and_busy_authority() {
    let owner = local_gate();
    let allowed = permit(&owner);
    let sibling_permit = permit(&local_gate());
    let mut a = Pair::new();
    let other = Pair::new();
    let gate = make_gate(&owner, &a);
    let disabled = ConsoleInputGate::new(
        owner,
        false,
        NAME.into(),
        TERMINAL.into(),
        GENERATION,
        a.session.clone(),
    )
    .unwrap();
    assert!(disabled
        .prepare(request("x"), &allowed, current(&a))
        .is_err());
    assert!(gate
        .prepare(request("x"), &sibling_permit, current(&a))
        .is_err());
    assert!(gate
        .prepare(request("x"), &allowed, current(&other))
        .is_err());
    assert!(gate
        .prepare(
            request("x"),
            &allowed,
            CurrentConsole {
                generation: &[2; 16],
                ..current(&a)
            }
        )
        .is_err());
    assert!(gate
        .prepare(
            request("x"),
            &allowed,
            CurrentConsole {
                terminal: "00112233445566778899aabbccddee00",
                ..current(&a)
            }
        )
        .is_err());
    assert!(gate
        .prepare(
            request("x"),
            &allowed,
            CurrentConsole {
                busy: true,
                ..current(&a)
            }
        )
        .is_err());
    for (field, invalid) in [
        ("operation", json!("other")),
        ("name", json!("../x")),
        ("terminal", json!("FF112233445566778899aabbccddeeff")),
        ("text", json!(8)),
        ("text", json!("𐀀".repeat(2049))),
    ] {
        let mut body = data("x");
        body[field] = invalid;
        assert!(InputRequest::parse(&body).is_err());
    }
    let mut body = data("x");
    body["path"] = json!("extra");
    assert!(InputRequest::parse(&body).is_err());
    a.no_data();
    let text = "а𐀀\x1b\0\n";
    gate.prepare(request(text), &allowed, current(&a))
        .unwrap()
        .send()
        .unwrap();
    a.exact(text.as_bytes());
}
#[test]
fn fifo_and_cancelled_ticket_never_send_out_of_order() {
    let owner = local_gate();
    let permit = permit(&owner);
    let mut a = Pair::new();
    let gate = make_gate(&owner, &a);
    let first = gate
        .prepare(request("first"), &permit, current(&a))
        .unwrap();
    let dropped = gate
        .prepare(request("dropped"), &permit, current(&a))
        .unwrap();
    let second = gate
        .prepare(request("second"), &permit, current(&a))
        .unwrap();
    let third = gate
        .prepare(request("third"), &permit, current(&a))
        .unwrap();
    let t3 = thread::spawn(move || third.send().unwrap());
    let t2 = thread::spawn(move || second.send().unwrap());
    drop(dropped);
    a.no_data();
    first.send().unwrap();
    t2.join().unwrap();
    t3.join().unwrap();
    a.exact(b"firstsecondthird");
    a.no_data();
}
#[test]
fn queue_timeout_before_write_and_cap_are_fail_closed_but_not_replayed() {
    let owner = local_gate();
    let permit = permit(&owner);
    let mut a = Pair::new();
    let gate = make_gate(&owner, &a);
    let first = gate
        .prepare(request("first"), &permit, current(&a))
        .unwrap();
    let second = gate
        .prepare_until(
            request("expired"),
            &permit,
            current(&a),
            Instant::now() + Duration::from_millis(70),
        )
        .unwrap();
    assert_eq!(second.send().unwrap_err().message(), TIMEOUT.message());
    a.no_data();
    let mut pending = Vec::new();
    for _ in 1..MAX_PENDING {
        pending.push(
            gate.prepare(request("never"), &permit, current(&a))
                .unwrap(),
        );
    }
    assert_eq!(
        gate.prepare(request("too many"), &permit, current(&a))
            .err()
            .unwrap()
            .message(),
        BUSY.message()
    );
    drop(pending);
    first.send().unwrap();
    gate.prepare(request("new"), &permit, current(&a))
        .unwrap()
        .send()
        .unwrap();
    a.exact(b"firstnew");
    a.no_data();
}
#[test]
fn ambiguous_partial_write_fences_same_generation_and_all_pending() {
    let owner = local_gate();
    let permit = permit(&owner);
    let mut a = Pair::new();
    let gate = make_gate(&owner, &a);
    let first = gate
        .prepare(request("prefix-suffix"), &permit, current(&a))
        .unwrap();
    let second = gate
        .prepare(request("pending"), &permit, current(&a))
        .unwrap();
    let result = first.send_with(|session, _, deadline| {
        assert_eq!(
            session.send_owner_bounded("prefix", deadline),
            InputWriteOutcome::Sent
        );
        // Synthetic transport uncertainty after real prefix reaches peer.
        InputWriteOutcome::Uncertain
    });
    assert_eq!(result.unwrap_err().message(), UNCERTAIN.message());
    assert_eq!(second.send().unwrap_err().message(), UNCERTAIN.message());
    assert!(gate
        .prepare(request("another"), &permit, current(&a))
        .is_err());
    a.exact(b"prefix");
    a.no_data();
}
#[test]
fn retire_during_admitted_write_suppresses_success_never_reroutes() {
    let owner = local_gate();
    let permit = permit(&owner);
    let mut a = Pair::new();
    let mut other = Pair::new();
    let gate = make_gate(&owner, &a);
    let active = gate.prepare(request("old"), &permit, current(&a)).unwrap();
    let queued = gate
        .prepare(request("queued"), &permit, current(&a))
        .unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (retired_tx, retired_rx) = mpsc::channel();
    let worker = thread::spawn(move || {
        active.send_with(|session, text, deadline| {
            let outcome = session.send_owner_bounded(text, deadline);
            started_tx.send(()).unwrap();
            retired_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            outcome
        })
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    gate.retire();
    assert!(queued.send().is_err());
    assert!(gate
        .prepare(request("new target"), &permit, current(&other))
        .is_err());
    retired_tx.send(()).unwrap();
    assert_eq!(
        worker.join().unwrap().unwrap_err().message(),
        STALE.message()
    );
    a.exact(b"old");
    a.no_data();
    other.no_data();
}
#[test]
fn ticket_panic_after_admission_fences_future_input() {
    let owner = local_gate();
    let permit = permit(&owner);
    let mut a = Pair::new();
    let gate = make_gate(&owner, &a);
    let first = gate.prepare(request("old"), &permit, current(&a)).unwrap();
    let second = gate
        .prepare(request("queued"), &permit, current(&a))
        .unwrap();
    let worker =
        thread::spawn(move || first.send_with(|_, _, _| panic!("synthetic transport panic")));
    assert!(worker.join().is_err());
    assert_eq!(second.send().unwrap_err().message(), UNCERTAIN.message());
    a.no_data();
}
