use super::*;
use std::sync::{mpsc, Barrier};

// Synthetic test secrets only; never use the production entropy source or
// read a Runtime capability file in these tests.
const BROWSER: &[u8] = b"browser-fixture-owner-only";
const OWNER: &[u8] = b"owner-fixture-owner-only";
const HOST: &[u8] = b"127.0.0.1:8765";
const ORIGIN: &[u8] = b"http://127.0.0.1:8765";
#[derive(Clone)]
struct MockClock(Arc<Mutex<Instant>>);
impl MockClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }
    fn advance(&self, value: Duration) {
        let mut now = self.0.lock().unwrap();
        *now += value;
    }
}
impl Clock for MockClock {
    fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
}
struct SyntheticEntropy {
    next: u8,
    fail_at: Option<u8>,
    collision_at: Option<u8>,
    initial: u8,
}
impl Entropy for SyntheticEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<()> {
        let n = self.next;
        self.next = self.next.wrapping_add(1);
        if self.fail_at == Some(n) {
            return Err(SessionError::Entropy);
        }
        bytes.fill(if self.collision_at == Some(n) {
            self.initial
        } else {
            n
        });
        Ok(())
    }
}
fn authority(
    gate: &LocalGate,
    mode: AuthorityMode,
    clock: &MockClock,
    start: u8,
    fail_at: Option<u8>,
    collision_at: Option<u8>,
) -> DesktopAuthority {
    DesktopAuthority::with_parts(
        gate,
        mode,
        Box::new(clock.clone()),
        Box::new(SyntheticEntropy {
            next: start,
            initial: start,
            fail_at,
            collision_at,
        }),
    )
    .unwrap()
}
fn owner(gate: &LocalGate) -> OwnerPermit {
    let host = format!("127.0.0.1:{}", gate.port());
    let origin = format!("http://{host}");
    gate.owner(
        "/api/project",
        &BrowserHeaders {
            host: Some(host.as_bytes()),
            origin: Some(origin.as_bytes()),
            browser: Some(BROWSER),
            owner: Some(OWNER),
        },
        BROWSER,
        OWNER,
    )
    .unwrap()
}
fn desktop(gate: &LocalGate) -> DesktopPermit {
    let host = format!("127.0.0.1:{}", gate.port());
    gate.desktop("/api/paseo-command", Some(host.as_bytes()), None)
        .unwrap()
}
fn synthetic(value: u8, count: usize) -> String {
    format!("{value:02x}").repeat(count)
}

#[test]
fn exact_existing_pair_and_owner_body_shapes() {
    use serde_json::json;
    assert_eq!(pairing_scope(&json!({"op":"pair"})), Some(Scope::Shell));
    assert_eq!(pairing_scope(&json!({"op":"pair-lyra"})), Some(Scope::Lyra));
    for value in [
        json!({"op":"pair","scope":"lyra"}),
        json!({"op":"pair-lyra","extra":true}),
        json!({"op":"poll"}),
        json!({"op":null}),
        json!("pair"),
    ] {
        assert_eq!(pairing_scope(&value), None);
    }
    assert_eq!(
        OwnerPairAction::parse(&json!({"operation":"desktop-approvals-pair","name":""})),
        Some(OwnerPairAction::Issue)
    );
    assert_eq!(
        OwnerPairAction::parse(&json!({"operation":"desktop-approvals-revoke","name":""})),
        Some(OwnerPairAction::Revoke)
    );
    for value in [
        json!({"operation":"desktop-approvals-pair","name":"vm"}),
        json!({"operation":"desktop-approvals-pair","name":"","extra":true}),
        json!({"operation":"desktop-approvals-install","name":""}),
        json!({"operation":"desktop-approvals-pair"}),
    ] {
        assert_eq!(OwnerPairAction::parse(&value), None);
    }
}

#[test]
fn exact_origin_host_owner_and_body_admission() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let auth = authority(&gate, AuthorityMode::FullOwner, &clock, 0x10, None, None);
    assert!(gate
        .desktop("/api/paseo-command", Some(HOST), None)
        .is_some());
    for (path, host, origin) in [
        ("/api/paseo-command?query=1", Some(HOST), None),
        ("/api/project", Some(HOST), None),
        (
            "/api/paseo-command",
            Some(b"localhost:8765".as_slice()),
            None,
        ),
        (
            "/api/paseo-command",
            Some(b"127.0.0.1:8766".as_slice()),
            None,
        ),
        ("/api/paseo-command", None, None),
        ("/api/paseo-command", Some(HOST), Some(ORIGIN)),
        ("/api/paseo-command", Some(HOST), Some(b"".as_slice())),
    ] {
        assert!(gate.desktop(path, host, origin).is_none());
    }
    let good = BrowserHeaders {
        host: Some(HOST),
        origin: Some(ORIGIN),
        browser: Some(BROWSER),
        owner: Some(OWNER),
    };
    assert!(gate.owner("/api/project", &good, BROWSER, OWNER).is_some());
    assert!(gate
        .owner("/api/paseo-command", &good, BROWSER, OWNER)
        .is_none());
    for headers in [
        BrowserHeaders {
            host: Some(b"other"),
            ..good
        },
        BrowserHeaders {
            origin: None,
            ..good
        },
        BrowserHeaders {
            origin: Some(b"https://127.0.0.1:8765"),
            ..good
        },
        BrowserHeaders {
            browser: Some(OWNER),
            ..good
        },
        BrowserHeaders {
            owner: None,
            ..good
        },
        BrowserHeaders {
            owner: Some(BROWSER),
            ..good
        },
        BrowserHeaders {
            owner: Some(&[0xff]),
            ..good
        },
    ] {
        assert!(gate
            .owner("/api/project", &headers, BROWSER, OWNER)
            .is_none());
    }
    assert_eq!(gate.browser_body_limit("/api/project"), LARGE_BODY);
    assert_eq!(gate.browser_body_limit("/api/project?x=1"), SMALL_BODY);
    let d = desktop(&gate);
    let local = synthetic(0x10, 32);
    assert_eq!(auth.body_limit(&d, local.as_bytes()).unwrap(), LARGE_BODY);
    assert_eq!(auth.body_limit(&d, b"unknown").unwrap(), SMALL_BODY);
    let code = auth.issue(owner(&gate)).unwrap();
    assert_eq!(
        auth.body_limit(&d, code.as_str().as_bytes()).unwrap(),
        SMALL_BODY
    );
    let shell = auth
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .unwrap();
    assert_eq!(
        auth.body_limit(&d, shell.as_str().as_bytes()).unwrap(),
        SMALL_BODY
    );
    let second = LocalGate::new(8765).unwrap();
    assert!(matches!(
        auth.issue(owner(&second)),
        Err(SessionError::Denied)
    ));
    assert!(matches!(
        auth.revoke(owner(&second)),
        Err(SessionError::Denied)
    ));
    assert!(auth
        .pair(&desktop(&second), b"x", Scope::Shell)
        .unwrap()
        .is_none());
    assert_eq!(
        auth.current_scope(&desktop(&second), shell.as_str().as_bytes())
            .unwrap(),
        None
    );
    assert_eq!(
        auth.current_scope(&d, shell.as_str().as_bytes()).unwrap(),
        Some(Scope::Shell)
    );
}

#[test]
fn exact_120_second_pairing_wrong_codes_do_not_consume_and_rotation_revokes() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let auth = authority(&gate, AuthorityMode::FullOwner, &clock, 0x20, None, None);
    let d = desktop(&gate);
    let code = auth.issue(owner(&gate)).unwrap();
    assert_eq!(code.as_str().len(), 24);
    assert!(!auth.paired().unwrap());
    for wrong in [
        "".to_owned(),
        "1".repeat(23),
        "1".repeat(25),
        "G".repeat(24),
        "é".repeat(12),
        synthetic(0x99, 12),
    ] {
        assert!(auth
            .pair(&d, wrong.as_bytes(), Scope::Shell)
            .unwrap()
            .is_none());
    }
    assert_eq!(
        auth.current_scope(&d, code.as_str().as_bytes()).unwrap(),
        None
    );
    clock.advance(PAIRING_AGE - Duration::from_nanos(1));
    let session = auth
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .unwrap();
    assert_eq!(session.as_str().len(), 64);
    assert!(auth.paired().unwrap());
    assert_eq!(
        auth.current_scope(&d, session.as_str().as_bytes()).unwrap(),
        Some(Scope::Shell)
    );
    assert!(auth
        .pair(&d, code.as_str().as_bytes(), Scope::Lyra)
        .unwrap()
        .is_none());
    clock.advance(Duration::from_secs(3600)); // Paired session has no TTL in the existing contract.
    assert_eq!(
        auth.current_scope(&d, session.as_str().as_bytes()).unwrap(),
        Some(Scope::Shell)
    );
    let next = auth.issue(owner(&gate)).unwrap();
    assert!(!auth.paired().unwrap());
    assert_eq!(
        auth.current_scope(&d, session.as_str().as_bytes()).unwrap(),
        None
    );
    clock.advance(PAIRING_AGE);
    assert!(auth
        .pair(&d, next.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .is_none());
    let last = auth.issue(owner(&gate)).unwrap();
    assert!(auth
        .pair(&d, next.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .is_none());
    let lyra = auth
        .pair(&d, last.as_str().as_bytes(), Scope::Lyra)
        .unwrap()
        .unwrap();
    assert_eq!(
        auth.current_scope(&d, lyra.as_str().as_bytes()).unwrap(),
        Some(Scope::Lyra)
    );
    assert_eq!(
        auth.body_limit(&d, lyra.as_str().as_bytes()).unwrap(),
        LARGE_BODY
    );
    auth.revoke(owner(&gate)).unwrap();
    assert!(!auth.paired().unwrap());
    assert_eq!(
        auth.current_scope(&d, lyra.as_str().as_bytes()).unwrap(),
        None
    );
    assert_eq!(
        auth.current_scope(&d, synthetic(0x20, 32).as_bytes())
            .unwrap(),
        Some(Scope::Lyra)
    );
}

#[test]
fn local_publication_exact_gate_and_conditional_shutdown() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let auth = authority(&gate, AuthorityMode::FullOwner, &clock, 0x30, None, None);
    let d = desktop(&gate);
    assert!(auth.local_publication(Platform::Other).unwrap().is_none());
    let wrong_port = LocalGate::new(12345).unwrap();
    let elsewhere = authority(
        &wrong_port,
        AuthorityMode::FullOwner,
        &clock,
        0x31,
        None,
        None,
    );
    assert!(elsewhere
        .local_publication(Platform::Darwin)
        .unwrap()
        .is_none());
    let publication = auth.local_publication(Platform::Darwin).unwrap().unwrap();
    let expected = format!(
        "{{\n  \"key\": \"{}\",\n  \"port\": 8765\n}}",
        synthetic(0x30, 32)
    );
    assert_eq!(publication.as_bytes(), expected.as_bytes());
    assert!(matches!(
        elsewhere.mark_published(&publication),
        Err(SessionError::Denied)
    ));
    auth.mark_published(&publication).unwrap();
    let code = auth.issue(owner(&gate)).unwrap();
    let paired = auth
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .unwrap();
    let local = synthetic(0x30, 32);
    assert_eq!(
        auth.with_exact_scope(&d, local.as_bytes(), Scope::Shell, || "wrong")
            .unwrap(),
        None
    );
    assert_eq!(
        auth.with_exact_scope(&d, paired.as_str().as_bytes(), Scope::Lyra, || "wrong")
            .unwrap(),
        None
    );
    assert_eq!(
        auth.with_exact_scope(&d, local.as_bytes(), Scope::Lyra, || "lyra")
            .unwrap(),
        Some("lyra")
    );
    assert_eq!(
        auth.with_exact_scope(&d, paired.as_str().as_bytes(), Scope::Shell, || "shell")
            .unwrap(),
        Some("shell")
    );
    auth.revoke(owner(&gate)).unwrap();
    assert_eq!(
        auth.current_scope(&d, local.as_bytes()).unwrap(),
        Some(Scope::Lyra)
    );
    assert_eq!(
        auth.current_scope(&d, paired.as_str().as_bytes()).unwrap(),
        None
    );
    let receipt = auth.shutdown().unwrap().unwrap();
    assert!(receipt.matches_current(publication.as_bytes()));
    for raw in [
        format!("{{\"key\":\"{}\",\"port\":8765}}", synthetic(0x7f, 32)),
        format!("{{\"key\":\"{local}\",\"port\":8766}}"),
        format!("{{\"key\":\"{local}\",\"key\":\"{local}\",\"port\":8765}}"),
        format!("{{\"key\":\"{local}\",\"port\":8765,\"extra\":true}}"),
        "{}".into(),
        "x".repeat(257),
    ] {
        assert!(!receipt.matches_current(raw.as_bytes()));
    }
    assert_eq!(auth.current_scope(&d, local.as_bytes()).unwrap(), None);
    assert!(auth.shutdown().unwrap().is_none());
    assert!(auth.local_publication(Platform::Darwin).unwrap().is_none());
    assert!(matches!(
        auth.issue(owner(&gate)),
        Err(SessionError::Closed)
    ));
    // New Runtime instance, even at same address: old local key/session die;
    // old shutdown receipt cannot match the new file or remove it.
    let replacement = authority(&gate, AuthorityMode::FullOwner, &clock, 0x40, None, None);
    let new_file = replacement
        .local_publication(Platform::Darwin)
        .unwrap()
        .unwrap();
    assert!(!receipt.matches_current(new_file.as_bytes()));
    assert_eq!(
        replacement.current_scope(&d, local.as_bytes()).unwrap(),
        None
    );
    assert!(matches!(
        replacement.mark_published(&publication),
        Err(SessionError::Denied)
    ));
}

#[test]
fn existing_shell_only_fixture_has_no_lyra_scope_or_local_capability() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let auth = authority(&gate, AuthorityMode::ShellFixture, &clock, 0x50, None, None);
    let d = desktop(&gate);
    assert!(auth.local_publication(Platform::Darwin).unwrap().is_none());
    let code = auth.issue(owner(&gate)).unwrap();
    assert!(auth
        .pair(&d, code.as_str().as_bytes(), Scope::Lyra)
        .unwrap()
        .is_none());
    let token = auth
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .unwrap();
    assert_eq!(
        auth.current_scope(&d, token.as_str().as_bytes()).unwrap(),
        Some(Scope::Shell)
    );
    assert_eq!(
        auth.body_limit(&d, token.as_str().as_bytes()).unwrap(),
        SMALL_BODY
    );
    assert!(auth.shutdown().unwrap().is_none());
}

#[test]
fn entropy_failure_is_fail_closed_and_collision_never_elevates_shell() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let d = desktop(&gate);
    let issue_fail = authority(
        &gate,
        AuthorityMode::FullOwner,
        &clock,
        0x60,
        Some(0x63),
        None,
    );
    let first = issue_fail.issue(owner(&gate)).unwrap();
    let session = issue_fail
        .pair(&d, first.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .unwrap();
    assert!(matches!(
        issue_fail.issue(owner(&gate)),
        Err(SessionError::Entropy)
    ));
    assert_eq!(
        issue_fail
            .current_scope(&d, session.as_str().as_bytes())
            .unwrap(),
        None
    );
    assert!(!issue_fail.paired().unwrap());
    let pair_fail = authority(
        &gate,
        AuthorityMode::FullOwner,
        &clock,
        0x60,
        Some(0x62),
        None,
    );
    let code = pair_fail.issue(owner(&gate)).unwrap();
    assert!(matches!(
        pair_fail.pair(&d, code.as_str().as_bytes(), Scope::Shell),
        Err(SessionError::Entropy)
    ));
    assert!(pair_fail
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .is_none());
    assert!(!pair_fail.paired().unwrap());
    let collision = authority(
        &gate,
        AuthorityMode::FullOwner,
        &clock,
        0x60,
        None,
        Some(0x62),
    );
    let code = collision.issue(owner(&gate)).unwrap();
    assert!(matches!(
        collision.pair(&d, code.as_str().as_bytes(), Scope::Shell),
        Err(SessionError::SecretCollision)
    ));
    assert!(collision
        .pair(&d, code.as_str().as_bytes(), Scope::Shell)
        .unwrap()
        .is_none());
    assert!(!collision.paired().unwrap());
    assert_eq!(
        collision
            .current_scope(&d, synthetic(0x60, 32).as_bytes())
            .unwrap(),
        Some(Scope::Lyra)
    );
}

#[test]
fn concurrent_pair_has_exactly_one_success_and_revoke_waits_for_short_claim() {
    let gate = LocalGate::new(8765).unwrap();
    let clock = MockClock::new();
    let auth = authority(&gate, AuthorityMode::FullOwner, &clock, 0x70, None, None);
    let d = desktop(&gate);
    let code = auth.issue(owner(&gate)).unwrap();
    let start = Barrier::new(3);
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            start.wait();
            auth.pair(&d, code.as_str().as_bytes(), Scope::Shell)
                .unwrap()
        });
        let b = s.spawn(|| {
            start.wait();
            auth.pair(&d, code.as_str().as_bytes(), Scope::Lyra)
                .unwrap()
        });
        start.wait();
        (a.join().unwrap(), b.join().unwrap())
    });
    let session = match (a, b) {
        (Some(token), None) | (None, Some(token)) => token,
        _ => panic!("pair was not one-shot"),
    };
    assert!(auth
        .current_scope(&d, session.as_str().as_bytes())
        .unwrap()
        .is_some());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (revoke_tx, revoke_rx) = mpsc::channel();
    std::thread::scope(|s| {
        let session_bytes = session.as_str().as_bytes();
        let authority = &auth;
        let desktop_permit = &d;
        let claim = s.spawn(move || {
            authority
                .with_authenticated(desktop_permit, session_bytes, |scope| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    scope
                })
                .unwrap()
        });
        entered_rx.recv().unwrap();
        let permit = owner(&gate);
        let revoke = s.spawn(move || {
            authority.revoke(permit).unwrap();
            revoke_tx.send(()).unwrap();
        });
        // Revoke cannot traverse the short existing claim decision lock.
        assert!(revoke_rx.recv_timeout(Duration::from_millis(20)).is_err());
        release_tx.send(()).unwrap();
        assert!(claim.join().unwrap().is_some());
        revoke_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        revoke.join().unwrap();
    });
    assert_eq!(
        auth.current_scope(&desktop(&gate), session.as_str().as_bytes())
            .unwrap(),
        None
    );
}
