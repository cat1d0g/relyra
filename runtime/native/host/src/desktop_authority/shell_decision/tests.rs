use super::super::{BrowserHeaders, IssuedToken, OwnerPermit, Platform};
use super::*;
use lyra_runtime_core::Bridge;
use serde_json::{json, Value};
use std::ffi::CString;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Barrier};
use std::time::Duration;

const VM: &str = "lyra-qemu-test";
const OTHER: &str = "lyra-qemu-other";
const BOOT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ALT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TICKET: &str = "11111111111111111111111111111111";
const HOST: &str = "fixture-host";
const AGENT: &str = "fixture_agent";
struct Fixture {
    gate: LocalGate,
    auth: DesktopAuthority,
}
impl Fixture {
    fn new(mode: AuthorityMode) -> Self {
        let gate = LocalGate::new(8765).unwrap();
        let auth = DesktopAuthority::new(&gate, mode).unwrap();
        Self { gate, auth }
    }
    fn owner_permit(&self) -> OwnerPermit {
        let browser = b"synthetic-browser-only";
        let owner = b"synthetic-owner-only";
        self.gate
            .owner(
                "/api/project",
                &BrowserHeaders {
                    host: Some(b"127.0.0.1:8765"),
                    origin: Some(b"http://127.0.0.1:8765"),
                    browser: Some(browser),
                    owner: Some(owner),
                },
                browser,
                owner,
            )
            .unwrap()
    }
    fn desktop(&self) -> DesktopPermit {
        self.gate
            .desktop("/api/paseo-command", Some(b"127.0.0.1:8765"), None)
            .unwrap()
    }
    fn pair(&self, scope: Scope) -> IssuedToken {
        let code = self.auth.issue(self.owner_permit()).unwrap();
        self.auth
            .pair(&self.desktop(), code.as_str().as_bytes(), scope)
            .unwrap()
            .unwrap()
    }
    fn bridge(&self) -> OwnerBridge<'_> {
        OwnerBridge {
            gate: &self.gate,
            vm: VM,
            generation: BOOT,
        }
    }
    fn compare(
        &self,
        key: &[u8],
        o: &OwnerBridge<'_>,
        p: Option<&Pending<'_>>,
        raw: &[u8],
    ) -> Outcome<bool> {
        self.auth
            .with_chat_shell_match(&self.desktop(), key, o, p, raw, |m| {
                m.choice() == &Choice::Allow
            })
            .unwrap()
    }
}
fn pending() -> Pending<'static> {
    Pending {
        kind: "shell-command",
        origin_vm: VM,
        origin_generation: BOOT,
        host_id: HOST,
        origin_host_id: HOST,
        parent: AGENT,
        approval: TICKET,
        expires: Instant::now() + Duration::from_secs(5),
    }
}
fn answer() -> Value {
    json!({"op":"answer-chat-shell","vm":VM,"hostId":HOST,"parent":AGENT,"id":TICKET,"choice":"allow"})
}
fn encode(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}
#[test]
fn exact_closed_shape_and_two_distinct_decisions_only() {
    let f = Fixture::new(AuthorityMode::FullOwner);
    let s = f.pair(Scope::Shell);
    let k = s.as_str().as_bytes();
    let o = f.bridge();
    let p = pending();
    assert_eq!(
        f.compare(k, &o, Some(&p), &encode(&answer())),
        Outcome::Matched(true)
    );
    let mut deny = answer();
    deny["choice"] = json!("deny");
    assert_eq!(
        f.compare(k, &o, Some(&p), &encode(&deny)),
        Outcome::Matched(false)
    );
    let mut bad = Vec::new();
    for field in ["vm", "op", "hostId", "parent", "id", "choice"] {
        let mut b = answer();
        b.as_object_mut().unwrap().remove(field);
        bad.push(encode(&b));
    }
    for (field, val) in [
        ("op", json!("answer")),
        ("choice", json!("always")),
        ("choice", json!(true)),
        ("scope", json!("shell")),
        ("command", json!("not-read")),
        ("stdout", json!("not-read")),
        ("expiresAt", json!(9999)),
        ("vm", json!("../x")),
        ("hostId", json!("")),
        ("parent", json!("a/b")),
        ("id", json!("0")),
    ] {
        let mut b = answer();
        b[field] = val;
        bad.push(encode(&b));
    }
    let raw = String::from_utf8(encode(&answer())).unwrap();
    bad.push(raw.replacen('{', r#"{"choice":"deny","#, 1).into_bytes());
    bad.push(vec![b' '; SMALL_BODY + 1]);
    for b in bad {
        assert_eq!(f.compare(k, &o, Some(&p), &b), Outcome::Invalid);
    }
    let escaped = raw.replace("fixture-host", r#"fixt\u0075re-host"#);
    assert_eq!(
        f.compare(k, &o, Some(&p), escaped.as_bytes()),
        Outcome::Matched(true)
    );
}
#[test]
fn exact_inherited_pair_and_gate_not_lyra_auto_revoked_or_fixture() {
    let f = Fixture::new(AuthorityMode::FullOwner);
    let s = f.pair(Scope::Shell);
    let k = s.as_str().as_bytes();
    let raw = encode(&answer());
    let o = f.bridge();
    let p = pending();
    let publication = f.auth.local_publication(Platform::Darwin).unwrap().unwrap();
    let val: Value = serde_json::from_slice(publication.as_bytes()).unwrap();
    assert_eq!(
        f.compare(val["key"].as_str().unwrap().as_bytes(), &o, Some(&p), &raw),
        Outcome::Forbidden
    );
    let foreign = Fixture::new(AuthorityMode::FullOwner);
    assert_eq!(
        f.compare(k, &foreign.bridge(), Some(&p), &raw),
        Outcome::Forbidden
    );
    assert_eq!(
        f.auth
            .with_chat_shell_match(&foreign.desktop(), k, &o, Some(&p), &raw, |_| ())
            .unwrap(),
        Outcome::Forbidden
    );
    assert!(f
        .gate
        .desktop(
            "/api/paseo-command",
            Some(b"127.0.0.1:8765"),
            Some(b"http://127.0.0.1:8765")
        )
        .is_none());
    f.auth.revoke(f.owner_permit()).unwrap();
    assert_eq!(f.compare(k, &o, Some(&p), &raw), Outcome::Forbidden);
    let lyra = f.pair(Scope::Lyra);
    assert_eq!(
        f.compare(lyra.as_str().as_bytes(), &o, Some(&p), &raw),
        Outcome::Forbidden
    );
    let replacement = f.pair(Scope::Shell);
    assert_eq!(f.compare(k, &o, Some(&p), &raw), Outcome::Forbidden);
    assert_eq!(
        f.compare(replacement.as_str().as_bytes(), &o, Some(&p), &raw),
        Outcome::Matched(true)
    );
    let limited = Fixture::new(AuthorityMode::ShellFixture);
    let ls = limited.pair(Scope::Shell);
    assert_eq!(
        limited.compare(ls.as_str().as_bytes(), &limited.bridge(), Some(&p), &raw),
        Outcome::Forbidden
    );
}
#[test]
fn cross_vm_host_parent_ticket_generation_stale_and_deadline_win() {
    let f = Fixture::new(AuthorityMode::FullOwner);
    let s = f.pair(Scope::Shell);
    let k = s.as_str().as_bytes();
    let p = pending();
    let raw = encode(&answer());
    let o = f.bridge();
    for (field, value) in [
        ("vm", OTHER),
        ("hostId", "other-host"),
        ("parent", "other-agent"),
        ("id", ALT),
    ] {
        let mut a = answer();
        a[field] = json!(value);
        assert_eq!(f.compare(k, &o, Some(&p), &encode(&a)), Outcome::Stale);
    }
    for p in [
        Pending {
            kind: "mcp-call",
            ..pending()
        },
        Pending {
            kind: "command",
            ..pending()
        },
        Pending {
            origin_vm: OTHER,
            ..pending()
        },
        Pending {
            origin_generation: ALT,
            ..pending()
        },
        Pending {
            origin_host_id: "wrong",
            ..pending()
        },
        Pending {
            expires: Instant::now(),
            ..pending()
        },
    ] {
        assert_eq!(f.compare(k, &o, Some(&p), &raw), Outcome::Stale);
    }
    assert_eq!(
        f.compare(
            k,
            &OwnerBridge {
                generation: "",
                ..f.bridge()
            },
            Some(&p),
            &raw
        ),
        Outcome::Stale
    );
    assert_eq!(f.compare(k, &o, None, &raw), Outcome::Stale);
}
#[test]
fn match_alone_does_not_consume_or_execute_then_concurrent_replays_claim_once() {
    let f = Fixture::new(AuthorityMode::FullOwner);
    let session = f.pair(Scope::Shell);
    let key = session.as_str().as_bytes();
    let (a, _peer) = UnixStream::pair().unwrap();
    let bridge = Arc::new(Bridge::from_owner_stream(a).unwrap());
    let id = CString::new("safe-synthetic-request").unwrap();
    let ticket = CString::new(TICKET).unwrap();
    let record=CString::new(encode(&json!({"kind":"shell-command","vm":VM,"boot":BOOT,"host":HOST,"originHost":HOST,"parent":AGENT,"approval":TICKET}))).unwrap();
    assert!(bridge.owner_offer(&id, &ticket, &record));
    let mut millis = 0;
    let start = Instant::now();
    let stationary = bridge.owner_view(None, Some(&mut millis)).unwrap();
    let meta: Value = serde_json::from_slice(stationary.as_bytes()).unwrap();
    let p = Pending {
        kind: meta["kind"].as_str().unwrap(),
        origin_vm: meta["vm"].as_str().unwrap(),
        origin_generation: meta["boot"].as_str().unwrap(),
        host_id: meta["host"].as_str().unwrap(),
        origin_host_id: meta["originHost"].as_str().unwrap(),
        parent: meta["parent"].as_str().unwrap(),
        approval: meta["approval"].as_str().unwrap(),
        expires: start + Duration::from_millis(millis),
    };
    let raw = encode(&answer());
    for _ in 0..3 {
        assert_eq!(
            f.compare(key, &f.bridge(), Some(&p), &raw),
            Outcome::Matched(true)
        );
    }
    assert_eq!(bridge.owner_view(None, None), Some(stationary.clone()));
    assert!(!bridge.owner_finish(&id));
    let barrier = Barrier::new(8);
    let winners = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            handles.push(scope.spawn(|| {
                barrier.wait();
                f.auth
                    .with_chat_shell_match(&f.desktop(), key, &f.bridge(), Some(&p), &raw, |m| {
                        assert_eq!(m.choice(), &Choice::Allow);
                        bridge.owner_view(Some(&ticket), None) == Some(stationary.clone())
                    })
                    .unwrap()
                    == Outcome::Matched(true)
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum::<usize>()
    });
    assert_eq!(winners, 1);
    // Even deliberately replaying a retained metadata *copy* cannot claim.
    assert_eq!(
        f.auth
            .with_chat_shell_match(&f.desktop(), key, &f.bridge(), Some(&p), &raw, |_| bridge
                .owner_view(Some(&ticket), None)
                .is_some())
            .unwrap(),
        Outcome::Matched(false)
    );
    assert!(bridge.owner_view(None, None).is_none());
    assert!(bridge.owner_finish(&id));
    assert!(!bridge.owner_finish(&id));
}

#[test]
fn explicit_revoke_waits_for_current_short_match_claim_then_all_further_answers_fail() {
    // Barriers here intentionally suspend an otherwise instantaneous callback
    // to prove ordering; the production shape must never wait for I/O here.
    use std::sync::mpsc;
    let f = Fixture::new(AuthorityMode::FullOwner);
    let s = f.pair(Scope::Shell);
    let k = s.as_str().as_bytes();
    let raw = encode(&answer());
    let p = pending();
    let (a, _peer) = UnixStream::pair().unwrap();
    let bridge = Bridge::from_owner_stream(a).unwrap();
    let id = CString::new("one-synthetic-claim").unwrap();
    let ticket = CString::new(TICKET).unwrap();
    let record = CString::new("opaque-synthetic-metadata").unwrap();
    assert!(bridge.owner_offer(&id, &ticket, &record));
    let (inside_tx, inside_rx) = mpsc::channel();
    let (advance_tx, advance_rx) = mpsc::channel();
    let (started_tx, started_rx) = mpsc::channel();
    let (revoked_tx, revoked_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let fa = &f;
        let br = &bridge;
        let ke = &ticket;
        let re = &record;
        let bound = &raw;
        let pe = &p;
        let a = scope.spawn(move || {
            fa.auth
                .with_chat_shell_match(&fa.desktop(), k, &fa.bridge(), Some(pe), bound, |_| {
                    inside_tx.send(()).unwrap();
                    advance_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    br.owner_view(Some(ke), None) == Some(re.clone())
                })
                .unwrap()
        });
        inside_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let fb = &f;
        let r = scope.spawn(move || {
            started_tx.send(()).unwrap();
            fb.auth.revoke(fb.owner_permit()).unwrap();
            revoked_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            revoked_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        advance_tx.send(()).unwrap();
        assert_eq!(a.join().unwrap(), Outcome::Matched(true));
        revoked_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        r.join().unwrap();
    });
    assert_eq!(
        f.compare(k, &f.bridge(), Some(&p), &raw),
        Outcome::Forbidden
    );
    assert!(bridge.owner_finish(&id));
}
