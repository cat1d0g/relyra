use super::*;
use crate::owner::vm_store::VmStore;
use std::{cell::Cell, os::unix::fs::PermissionsExt, process::Command};

const VM: &str = "lyra-qemu-test";
struct Fixture {
    temp: PathBuf,
    store: VmStore,
}
fn private(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}
fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
impl Fixture {
    fn new(skills: bool) -> Self {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let temp = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-native-restart-{}", crate::hex(&random)));
        private(&temp);
        let state_path = temp.join("state");
        let home = temp.join("home");
        let source = temp.join("source");
        for p in [
            &state_path,
            &home,
            &source,
            &state_path.join("vms"),
            &state_path.join("vms").join(VM),
        ] {
            private(p);
        }
        let vm = state_path.join("vms").join(VM);
        // Fixed synthetic small sparse QCOW2 metadata, no guest boot.
        for (name, backing) in [("base.qcow2", false), ("overlay.qcow2", true)] {
            let mut cmd = Command::new("qemu-img");
            cmd.current_dir(&vm).args(["create", "-q", "-f", "qcow2"]);
            if backing {
                cmd.args(["-F", "qcow2", "-b", "base.qcow2"]);
            }
            assert!(cmd.args([name, "6G"]).status().unwrap().success());
            fs::set_permissions(
                vm.join(name),
                fs::Permissions::from_mode(if backing { 0o600 } else { 0o400 }),
            )
            .unwrap();
        }
        write(&vm.join("seed.iso"), b"synthetic fixture");
        write(
            &vm.join("image.json"),
            serde_json::to_string(
                &json!({"verified_sha256":disk_provision::release().unwrap().1,"disk_gib":6}),
            )
            .unwrap()
            .as_bytes(),
        );
        let state = Arc::new(crate::state::StateRoot::open(&state_path, &source, &home).unwrap());
        Self {
            temp,
            store: VmStore::new(state, home, vec![source], skills, false).unwrap(),
        }
    }
    fn vm_file(&self, name: &str) -> PathBuf {
        self.store.state.path().join("vms").join(VM).join(name)
    }
    fn record(&self) -> RegisteredVm {
        self.store.load(VM).unwrap()
    }
    fn intent(&self) -> RestartIntent<u64> {
        RestartIntent::capture(&self.store, &self.record(), Some(generation(1)), true).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.temp).unwrap();
    }
}
fn generation(id: u64) -> RestartGeneration<u64> {
    RestartGeneration {
        child: id,
        terminal: format!("{id:032x}"),
    }
}

#[test]
fn existing_restart_matrix_rejects_stopped_and_inconsistent_owner() {
    let f = Fixture::new(false);
    let record = f.record();
    assert_eq!(
        RestartIntent::<u64>::capture(&f.store, &record, None, false)
            .err()
            .unwrap()
            .message(),
        NOT_RUNNING.message()
    );
    assert_eq!(
        RestartIntent::capture(&f.store, &record, Some(generation(1)), false)
            .err()
            .unwrap()
            .message(),
        UNCERTAIN_RESTART.message()
    );
    assert_eq!(
        RestartIntent::<u64>::capture(&f.store, &record, None, true)
            .err()
            .unwrap()
            .message(),
        UNCERTAIN_RESTART.message()
    );
    let intent = f.intent();
    assert!(intent
        .before_stop(&f.store, Some(&generation(2)), true)
        .is_err());
    assert!(intent
        .before_stop(&f.store, Some(&generation(1)), false)
        .is_err());
    assert!(intent
        .before_stop(&f.store, Some(&generation(1)), true)
        .is_ok());
}
#[test]
fn exact_metadata_and_mount_snapshot_recheck_before_stop_and_start() {
    let f = Fixture::new(false);
    let intent = f.intent();
    write(&f.vm_file("network.json"), b"\"offline\"");
    // Even semantically identical external publication changes saved bytes.
    assert!(intent
        .before_stop(&f.store, Some(&generation(1)), true)
        .is_err());
    assert!(intent.ready_after_reap(&f.store, false, false).is_err());
    fs::remove_file(f.vm_file("network.json")).unwrap();
    let intent = f.intent();
    let ready = intent.ready_after_reap(&f.store, false, false).unwrap();
    write(&f.store.state.path().join("worktrees.json"), b"{}");
    let calls = Cell::new(0);
    assert!(ready
        .start_once(&f.store, |_| {
            calls.set(calls.get() + 1);
            Ok(generation(2))
        })
        .is_err());
    assert_eq!(calls.get(), 0);
    fs::remove_file(f.store.state.path().join("worktrees.json")).unwrap();
    let intent = f.intent();
    let ready = intent.ready_after_reap(&f.store, false, false).unwrap();
    // Discrete same-size overlay replacement must be denied.
    let overlay = f.vm_file("overlay.qcow2");
    let old = f.vm_file("overlay-old.qcow2");
    fs::rename(&overlay, &old).unwrap();
    fs::copy(&old, &overlay).unwrap();
    assert!(ready
        .start_once(&f.store, |_| {
            calls.set(calls.get() + 1);
            Ok(generation(2))
        })
        .is_err());
    assert_eq!(calls.get(), 0);
}
#[test]
fn verified_absence_only_and_single_start_no_retry_same_handle_or_terminal() {
    let f = Fixture::new(false);
    assert!(f.intent().ready_after_reap(&f.store, true, false).is_err());
    assert!(f.intent().ready_after_reap(&f.store, false, true).is_err());
    let calls = Cell::new(0);
    let ready = f.intent().ready_after_reap(&f.store, false, false).unwrap();
    assert!(ready
        .start_once(&f.store, |_| {
            calls.set(calls.get() + 1);
            Err(Error::State("synthetic start uncertainty"))
        })
        .is_err());
    assert_eq!(calls.get(), 1);
    let ready = f.intent().ready_after_reap(&f.store, false, false).unwrap();
    assert!(ready
        .start_once(&f.store, |_| {
            calls.set(calls.get() + 1);
            Ok(generation(1))
        })
        .is_err());
    assert_eq!(calls.get(), 2);
    let ready = f.intent().ready_after_reap(&f.store, false, false).unwrap();
    assert!(ready
        .start_once(&f.store, |_| {
            calls.set(calls.get() + 1);
            Ok(RestartGeneration {
                child: 2,
                terminal: generation(1).terminal,
            })
        })
        .is_err());
    assert_eq!(calls.get(), 3);
    let ready = f.intent().ready_after_reap(&f.store, false, false).unwrap();
    ready
        .start_once(&f.store, |record| {
            calls.set(calls.get() + 1);
            assert!(record.same(&f.record()));
            Ok(generation(2))
        })
        .unwrap();
    assert_eq!(calls.get(), 4);
}
#[test]
fn rejects_active_required_resources_and_bad_geometry_before_stop() {
    let f = Fixture::new(true);
    assert!(RestartIntent::capture(&f.store, &f.record(), Some(generation(1)), true).is_err());
    let f = Fixture::new(false);
    write(
        &f.vm_file("image.json"),
        serde_json::to_string(
            &json!({"verified_sha256":disk_provision::release().unwrap().1,"disk_gib":7}),
        )
        .unwrap()
        .as_bytes(),
    );
    assert!(RestartIntent::capture(&f.store, &f.record(), Some(generation(1)), true).is_err());
}

#[test]
fn failed_or_uncertain_stop_never_produces_start_permit() {
    let f = Fixture::new(false);
    let stops = Cell::new(0);
    let intent = f.intent();
    assert!(intent
        .stop_verified(&f.store, || {
            stops.set(stops.get() + 1);
            Err(Error::State("synthetic stop uncertainty"))
        })
        .is_err());
    assert_eq!(stops.get(), 1);
    let intent = f.intent();
    assert!(intent
        .stop_verified(&f.store, || {
            stops.set(stops.get() + 1);
            Ok((true, false))
        })
        .is_err());
    assert_eq!(stops.get(), 2);
    let intent = f.intent();
    let ready = intent
        .stop_verified(&f.store, || {
            stops.set(stops.get() + 1);
            Ok((false, false))
        })
        .unwrap();
    let starts = Cell::new(0);
    ready
        .start_once(&f.store, |_| {
            starts.set(starts.get() + 1);
            Ok(generation(2))
        })
        .unwrap();
    assert_eq!(stops.get(), 3);
    assert_eq!(starts.get(), 1);
}
