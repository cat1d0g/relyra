use super::*;
use serde_json::json;

fn local(port: u16) -> Network {
    Network::requested(json!({"socks5":format!("127.0.0.1:{port}")})).unwrap()
}

fn record() -> RegisteredVm {
    let mut hardware = Hardware::defaults(true, false);
    hardware.pending = vec![Device::Ssh];
    let network = local(30101);
    RegisteredVm {
        name: "fixture".into(),
        raw_hardware: Some(hardware.persisted()),
        hardware,
        raw_network: Some(network.persisted()),
        network,
        ssh_port: Some(30103),
        shares: vec![],
        revision: Some("reviewed-old-revision".into()),
        geometry: None,
        manifest: json!({"disk_gib":3}),
        dir: (1, 2),
        marker: None,
        marker_mount: None,
        marker_forward: None,
        ssh_signature: Some([1; 32]),
        raw_image: b"old image bytes".to_vec(),
        raw_bridge: None,
        raw_shares: None,
    }
}

fn next(kind: Kind, old: &RegisteredVm, requested: Option<&Network>) -> RegisteredVm {
    let mut new = old.clone();
    match kind {
        Kind::SshBootstrap => {
            new.hardware.pending.clear();
            new.raw_hardware = Some(new.hardware.persisted());
            new.marker = None;
            new.marker_forward = Some(vm_lifecycle::FORWARD_VERSION.as_bytes().to_vec());
            new.ssh_signature = Some([2; 32]);
        }
        Kind::NetworkCas => {
            new.network = requested.unwrap().clone();
            new.raw_network = Some(new.network.persisted());
        }
    }
    new
}

#[test]
fn exact_cross_delta_and_partial_ssh_effects() {
    let old = record();
    let ssh = next(Kind::SshBootstrap, &old, None);
    assert!(validate_delta(Kind::SshBootstrap, &old, &ssh, None, None).is_ok());
    // Known partially completed pin/marker with unchanged hardware is
    // valid evidence after typed reconcile, not permission to re-enable.
    let mut partial = old.clone();
    partial.ssh_signature = Some([2; 32]);
    assert!(validate_delta(Kind::SshBootstrap, &old, &partial, None, None).is_ok());
    let network = local(30102);
    let new = next(Kind::NetworkCas, &ssh, Some(&network));
    assert!(validate_delta(Kind::NetworkCas, &ssh, &new, Some(&network), None).is_ok());
    assert!(validate_delta(Kind::SshBootstrap, &ssh, &new, None, None).is_err());
    assert!(validate_delta(Kind::NetworkCas, &old, &ssh, Some(&network), None).is_err());

    // Every independent raw and typed invariant not in the effect's
    // known delta remains fixed (including typed-only in-memory drift).
    for kind in [Kind::SshBootstrap, Kind::NetworkCas] {
        let request = (kind == Kind::NetworkCas).then_some(&network);
        let candidate = next(kind, &old, request);
        for mutation in [
            |r: &mut RegisteredVm| r.name += "-other",
            |r: &mut RegisteredVm| r.dir.1 += 1,
            |r: &mut RegisteredVm| r.raw_image.push(0),
            |r: &mut RegisteredVm| r.manifest["disk_gib"] = json!(4),
            |r: &mut RegisteredVm| r.raw_bridge = Some(vec![0]),
            |r: &mut RegisteredVm| r.raw_shares = Some(vec![0]),
            |r: &mut RegisteredVm| r.revision = None,
            |r: &mut RegisteredVm| r.ssh_port = Some(30104),
            |r: &mut RegisteredVm| r.marker_mount = Some(vec![0]),
            |r: &mut RegisteredVm| r.hardware.memory = 8192,
            |r: &mut RegisteredVm| r.hardware.cpus = 8,
            |r: &mut RegisteredVm| r.hardware.bridge = true,
            |r: &mut RegisteredVm| r.hardware.region = "london".into(),
            |r: &mut RegisteredVm| r.raw_hardware = Some(vec![0]),
            |r: &mut RegisteredVm| r.raw_network = Some(vec![0]),
            |r: &mut RegisteredVm| r.network = local(30105),
            |r: &mut RegisteredVm| r.ssh_signature = None,
        ] {
            let mut altered = candidate.clone();
            mutation(&mut altered);
            assert!(validate_delta(kind, &old, &altered, request, None).is_err());
        }
        if kind == Kind::NetworkCas {
            for mutation in [
                |r: &mut RegisteredVm| r.marker = Some(vec![0]),
                |r: &mut RegisteredVm| r.marker_forward = Some(vec![0]),
                |r: &mut RegisteredVm| r.ssh_signature = Some([3; 32]),
            ] {
                let mut altered = candidate.clone();
                mutation(&mut altered);
                assert!(validate_delta(kind, &old, &altered, request, None).is_err());
            }
        }
    }
}

struct Fake {
    events: Vec<&'static str>,
    saved: RegisteredVm,
    ssh: RegisteredVm,
    gateway: RegisteredVm,
    pool: RegisteredVm,
    fail: Option<usize>,
    wrong_ack: bool,
    partial_ssh: bool,
    mislabeled: Option<usize>,
    final_gate_unknown: bool,
    gate_on: bool,
}

impl Fake {
    fn new() -> Self {
        Self::with_record(record())
    }
    fn with_record(r: RegisteredVm) -> Self {
        Self {
            events: vec![],
            saved: r.clone(),
            ssh: r.clone(),
            gateway: r.clone(),
            pool: r,
            fail: None,
            wrong_ack: false,
            partial_ssh: false,
            mislabeled: None,
            final_gate_unknown: false,
            gate_on: false,
        }
    }
    fn event(&mut self, generation: &u64, label: &'static str) -> Result<()> {
        assert_eq!(*generation, 7);
        let id = self.events.len();
        self.events.push(label);
        if self.fail == Some(id) {
            Err(stale())
        } else {
            Ok(())
        }
    }
}

impl Effects<u64> for Fake {
    fn disabled(&mut self, g: &u64) -> Result<bool> {
        self.event(g, "disabled")?;
        if self.final_gate_unknown && self.events.len() > 1 {
            return Err(stale());
        }
        Ok(!self.gate_on)
    }
    fn admit(
        &mut self,
        g: &u64,
        _: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<()> {
        self.event(g, "admit")?;
        if !exact(&self.saved, before)
            || !exact(&self.pool, before)
            || !exact(&self.ssh, before)
            || !exact(&self.gateway, before)
            || requested.is_some_and(|n| *n != local(30101) && *n != local(30102))
        {
            return Err(stale());
        }
        Ok(())
    }
    fn acknowledge(
        &mut self,
        g: &u64,
        kind: Kind,
        before: &RegisteredVm,
        requested: Option<&Network>,
    ) -> Result<Acknowledgment> {
        // Model a possible durable write *even on lost ACK*. No retry.
        self.saved = next(kind, before, requested);
        match self.mislabeled {
            Some(0) => {
                self.saved.hardware = before.hardware.clone();
                self.saved.raw_hardware = before.raw_hardware.clone();
            }
            Some(1) => self.saved.marker = Some(b"pending".to_vec()),
            Some(2) => self.saved.marker_forward = None,
            Some(3) => self.saved.marker_forward = Some(b"old-version".to_vec()),
            _ => {}
        }
        self.event(g, "ack")?;
        if self.wrong_ack {
            let mut wrong = self.saved.clone();
            wrong.raw_image = vec![0];
            return Ok(Acknowledgment::Complete(wrong));
        }
        Ok(if self.partial_ssh {
            Acknowledgment::PartialSsh(self.saved.clone())
        } else {
            Acknowledgment::Complete(self.saved.clone())
        })
    }
    fn verify_saved(&mut self, g: &u64, after: &RegisteredVm) -> Result<()> {
        self.event(g, "verify_saved")?;
        if !exact(&self.saved, after) {
            return Err(stale());
        }
        Ok(())
    }
    fn rebase_ssh(&mut self, g: &u64, before: &RegisteredVm, after: &RegisteredVm) -> Result<()> {
        self.event(g, "rebase_ssh")?;
        assert!(exact(&self.ssh, before));
        self.ssh = after.clone();
        Ok(())
    }
    fn rebase_gateway(
        &mut self,
        g: &u64,
        before: &RegisteredVm,
        after: &RegisteredVm,
    ) -> Result<()> {
        self.event(g, "rebase_gateway")?;
        assert!(exact(&self.gateway, before));
        self.gateway = after.clone();
        Ok(())
    }
    fn publish(&mut self, g: &u64, before: &RegisteredVm, after: &RegisteredVm) -> Result<()> {
        self.event(g, "publish")?;
        assert!(exact(&self.pool, before));
        self.pool = after.clone();
        Ok(())
    }
    fn verify_all(&mut self, g: &u64, after: &RegisteredVm) -> Result<()> {
        self.event(g, "verify_all")?;
        assert!(
            exact(&self.ssh, after)
                && exact(&self.gateway, after)
                && exact(&self.pool, after)
                && exact(&self.saved, after)
        );
        Ok(())
    }
}

const ORDER: &[&str] = &[
    "disabled",
    "admit",
    "ack",
    "verify_saved",
    "rebase_ssh",
    "rebase_gateway",
    "publish",
    "verify_all",
    "disabled",
];

#[test]
fn two_transfers_share_one_receipt_and_never_enable() {
    let mut f = Fake::new();
    let mut fence = RebaseFence::new(7);
    let before = f.pool.clone();
    let ssh = fence
        .transfer(&7, Kind::SshBootstrap, &before, None, &mut f)
        .unwrap();
    assert_eq!(f.events, ORDER);
    assert!(!f.gate_on);
    f.events.clear();
    let network = local(30102);
    let after = fence
        .transfer(&7, Kind::NetworkCas, &ssh, Some(&network), &mut f)
        .unwrap();
    assert_eq!(f.events, ORDER);
    assert!(exact(&f.pool, &after));
    assert_eq!(fence.phase(), Phase::Ready);
    assert!(!f.gate_on);
}

#[test]
fn failure_at_every_boundary_is_sticky_and_never_retries_ack() {
    for kind in [Kind::SshBootstrap, Kind::NetworkCas] {
        let network = local(30102);
        let request = (kind == Kind::NetworkCas).then_some(&network);
        for failed in 0..ORDER.len() {
            let mut f = Fake::with_record(if kind == Kind::SshBootstrap {
                record()
            } else {
                next(Kind::SshBootstrap, &record(), None)
            });
            f.fail = Some(failed);
            let mut fence = RebaseFence::new(7);
            let before = f.pool.clone();
            assert!(fence.transfer(&7, kind, &before, request, &mut f).is_err());
            let expected = if failed == 0 || failed == ORDER.len() - 1 {
                Phase::Poisoned
            } else {
                Phase::DisabledFailure
            };
            assert_eq!(fence.phase(), expected);
            let events = f.events.clone();
            assert!(events.iter().filter(|x| **x == "ack").count() <= 1);
            // Even when every byte happened to commit/rebase, no retry.
            f.fail = None;
            let current = f.saved.clone();
            assert!(fence.transfer(&7, kind, &current, request, &mut f).is_err());
            assert_eq!(f.events, events);
            assert!(!f.gate_on);
        }
    }
}

#[test]
fn stale_handle_bad_profile_wrong_ack_and_uncertain_gate() {
    let before = next(Kind::SshBootstrap, &record(), None);
    let mut f = Fake::with_record(before.clone());
    let mut fence = RebaseFence::new(7);
    let network = local(30102);
    assert!(fence
        .transfer(&8, Kind::NetworkCas, &before, Some(&network), &mut f)
        .is_err());
    assert_eq!(fence.phase(), Phase::Ready);
    assert!(f.events.is_empty());
    for candidate in [
        Network::requested(json!({"socks5":"example.invalid:1"})).unwrap(),
        Network::requested(json!({"socks5":"127.0.0.1:30102:fake:fake"})).unwrap(),
        local(30109), // loopback alone is not a retained profile
    ] {
        let mut f = Fake::with_record(before.clone());
        let mut fence = RebaseFence::new(7);
        assert!(fence
            .transfer(&7, Kind::NetworkCas, &before, Some(&candidate), &mut f)
            .is_err());
        assert_eq!(fence.phase(), Phase::DisabledFailure);
        assert!(!f.events.contains(&"ack"));
        assert!(exact(&f.saved, &before));
    }
    f.wrong_ack = true;
    assert!(fence
        .transfer(&7, Kind::NetworkCas, &before, Some(&network), &mut f)
        .is_err());
    assert!(!f.events.contains(&"rebase_ssh"));
    let mut f = Fake::with_record(before.clone());
    f.gate_on = true;
    let mut fence = RebaseFence::new(7);
    assert!(fence
        .transfer(&7, Kind::NetworkCas, &before, Some(&network), &mut f)
        .is_err());
    assert_eq!(fence.phase(), Phase::Poisoned);
    assert_eq!(f.events, ["disabled"]);
    let mut f = Fake::with_record(before.clone());
    f.fail = Some(2);
    f.final_gate_unknown = true;
    let mut fence = RebaseFence::new(7);
    assert!(fence
        .transfer(&7, Kind::NetworkCas, &before, Some(&network), &mut f)
        .is_err());
    assert_eq!(fence.phase(), Phase::Poisoned);
}

#[test]
fn known_partial_ssh_rebases_cleanup_evidence_but_never_returns_enable_grant() {
    let before = record();
    let mut f = Fake::new();
    f.partial_ssh = true;
    let mut fence = RebaseFence::new(7);
    assert!(fence
        .transfer(&7, Kind::SshBootstrap, &before, None, &mut f)
        .is_err());
    assert_eq!(fence.phase(), Phase::DisabledFailure);
    assert_eq!(f.events, ORDER);
    assert!(!f.gate_on);
    assert!(exact(&f.pool, &f.saved));
    f.partial_ssh = false;
    let after = f.pool.clone();
    assert!(fence
        .transfer(&7, Kind::NetworkCas, &after, Some(&local(30102)), &mut f)
        .is_err());
    assert_eq!(f.events, ORDER);
}

#[test]
fn mislabeled_complete_without_final_receipt_never_grants_enable() {
    let before = record();
    for invalid in 0..4 {
        let mut f = Fake::new();
        f.mislabeled = Some(invalid);
        let mut fence = RebaseFence::new(7);
        assert!(fence
            .transfer(&7, Kind::SshBootstrap, &before, None, &mut f)
            .is_err());
        assert_eq!(fence.phase(), Phase::DisabledFailure);
        assert!(!f.gate_on);
        assert!(!f.events.contains(&"rebase_ssh"));
        assert!(!f.events.contains(&"publish"));
    }
    // A profile swap cannot slip in before completed SSH reconciliation.
    let mut f = Fake::new();
    let mut fence = RebaseFence::new(7);
    assert!(fence
        .transfer(&7, Kind::NetworkCas, &before, Some(&local(30102)), &mut f)
        .is_err());
    assert!(!f.events.contains(&"ack"));
}

#[test]
fn raw_scope_never_admits_changed_mount_receipt_or_unscoped_share() {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        sync::Arc,
    };
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let mut random = [0u8; 16];
    getrandom::getrandom(&mut random).unwrap();
    let root = Temp(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-composed-raw-unit-{}", crate::hex(&random))),
    );
    fs::DirBuilder::new().mode(0o700).create(&root.0).unwrap();
    for suffix in ["state", "source", "home", "project"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(root.0.join(suffix))
            .unwrap();
    }
    let state = Arc::new(
        crate::state::StateRoot::open(
            &root.0.join("state"),
            &root.0.join("source"),
            &root.0.join("home"),
        )
        .unwrap(),
    );
    let path = root.0.join("project");
    let m = fs::metadata(&path).unwrap();
    let share=super::super::Share::from_saved(json!({"key":"abcdef0123456789","path":path,"device":m.dev(),"inode":m.ino(),"mode":"read-write"})).unwrap();
    let mut before = record();
    before.shares = vec![share.clone()];
    before.raw_shares = Some(b"exact raw shares".to_vec());
    let scope = RawFixtureReceipt {
        state,
        name: before.name.clone(),
        dir: before.dir,
        skill: None,
        set: RawSet::Single,
        shares: vec![share],
        raw_shares: before.raw_shares.clone(),
        revision: before.revision.clone().unwrap(),
    };
    assert!(eligible(&before, Some(&scope)));
    assert!(!eligible(&before, None));
    let after = next(Kind::SshBootstrap, &before, None);
    assert!(validate_delta(Kind::SshBootstrap, &before, &after, None, Some(&scope)).is_ok());
    let network = local(30102);
    let next_network = next(Kind::NetworkCas, &after, Some(&network));
    assert!(validate_delta(
        Kind::NetworkCas,
        &after,
        &next_network,
        Some(&network),
        Some(&scope)
    )
    .is_ok());
    for mutate in [
        |r: &mut RegisteredVm| r.shares.clear(),
        |r: &mut RegisteredVm| r.shares.push(r.shares[0].clone()),
        |r: &mut RegisteredVm| r.raw_shares = Some(vec![0]),
        |r: &mut RegisteredVm| r.revision = None,
        |r: &mut RegisteredVm| r.shares[0].mode = "read-only".into(),
        |r: &mut RegisteredVm| r.shares[0].identity[1] += 1,
        |r: &mut RegisteredVm| r.shares[0].path.push("another"),
    ] {
        let mut r = next_network.clone();
        mutate(&mut r);
        assert!(
            validate_delta(Kind::NetworkCas, &after, &r, Some(&network), Some(&scope)).is_err()
        );
    }
}

#[test]
fn pair_scope_requires_both_exact_private_roots_modes_and_receipt() {
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        sync::Arc,
    };
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let mut random = [0u8; 16];
    getrandom::getrandom(&mut random).unwrap();
    let root = Temp(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-composed-pair-unit-{}", crate::hex(&random))),
    );
    fs::DirBuilder::new().mode(0o700).create(&root.0).unwrap();
    for suffix in ["state", "source", "home", "project-rw", "project-ro"] {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(root.0.join(suffix))
            .unwrap();
    }
    let state = Arc::new(
        crate::state::StateRoot::open(
            &root.0.join("state"),
            &root.0.join("source"),
            &root.0.join("home"),
        )
        .unwrap(),
    );
    let store = VmStore::new(state.clone(), root.0.join("home"), vec![], false, false).unwrap();
    let share = |name: &str, key: &str, mode: &str| {
        let path = root.0.join(name);
        let m = fs::metadata(&path).unwrap();
        super::super::Share::from_saved(
            json!({"key":key,"path":path,"device":m.dev(),"inode":m.ino(),"mode":mode}),
        )
        .unwrap()
    };
    let a = share("project-rw", "abcdef0123456789", "read-write");
    let b = share("project-ro", "0123456789abcdef", "read-only");
    let rows = vec![a.clone(), b.clone()];
    assert!(RawFixtureReceipt::check_pair_rows(&store, &rows).is_ok());
    assert!(RawFixtureReceipt::check_pair_rows(&store, std::slice::from_ref(&a)).is_err());
    assert!(RawFixtureReceipt::check_pair_rows(&store, &[a.clone(), a.clone()]).is_err());
    let mut bad = b.clone();
    bad.mode = "read-write".into();
    assert!(RawFixtureReceipt::check_pair_rows(&store, &[a.clone(), bad]).is_err());
    let mut bad = b.clone();
    bad.key = a.key.clone();
    assert!(RawFixtureReceipt::check_pair_rows(&store, &[a.clone(), bad]).is_err());
    let mut before = record();
    before.shares = rows.clone();
    before.raw_shares = Some(b"ordered pair raw metadata".to_vec());
    let scope = RawFixtureReceipt {
        state: state.clone(),
        name: before.name.clone(),
        dir: before.dir,
        skill: None,
        set: RawSet::Pair,
        shares: rows.clone(),
        raw_shares: before.raw_shares.clone(),
        revision: before.revision.clone().unwrap(),
    };
    assert!(eligible(&before, Some(&scope)));
    let after = next(Kind::SshBootstrap, &before, None);
    assert!(validate_delta(Kind::SshBootstrap, &before, &after, None, Some(&scope)).is_ok());
    let mut changed = after.clone();
    changed.shares.reverse();
    assert!(validate_delta(Kind::SshBootstrap, &before, &changed, None, Some(&scope)).is_err());
    let mut changed = after.clone();
    changed.shares.pop();
    assert!(validate_delta(Kind::SshBootstrap, &before, &changed, None, Some(&scope)).is_err());
    let old = root.0.join("project-ro");
    let displaced = root.0.join("displaced");
    fs::rename(&old, &displaced).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&old).unwrap();
    assert!(RawFixtureReceipt::check_pair_rows(&store, &rows).is_err());
    fs::remove_dir(&old).unwrap();
    fs::rename(displaced, &old).unwrap();
    assert!(RawFixtureReceipt::check_pair_rows(&store, &rows).is_ok());
}
