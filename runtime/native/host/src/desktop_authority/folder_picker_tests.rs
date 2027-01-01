//! Only fixed local synthetic child processes; never actual GUI, user paths,
//! providers, arbitrary command inputs, host credentials or network.
use super::*;
use crate::desktop_authority::BrowserHeaders;
use std::{os::unix::process::ExitStatusExt, sync::mpsc};

fn gate() -> LocalGate {
    LocalGate::new(18801).unwrap()
}
fn request() -> ChoiceRequest {
    ChoiceRequest::parse(&json!({"operation":"choose","name":""})).unwrap()
}
fn permit(gate: &LocalGate) -> OwnerPermit {
    let host = format!("127.0.0.1:{}", gate.port());
    let origin = format!("http://{host}");
    gate.owner(
        "/api/project",
        &BrowserHeaders {
            host: Some(host.as_bytes()),
            origin: Some(origin.as_bytes()),
            browser: Some(b"synthetic-browser"),
            owner: Some(b"synthetic-owner"),
        },
        b"synthetic-browser",
        b"synthetic-owner",
    )
    .unwrap()
}
fn picker(g: &LocalGate) -> FolderPicker {
    FolderPicker::new(g.clone(), PickerMode::InteractiveOwner)
}
fn printf(text: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/printf");
    cmd.args(["%s", text]);
    cmd
}
#[test]
fn exact_owner_gate_request_and_disabled_fixture_admission() {
    for value in [
        json!({"operation":"choose"}),
        json!({"operation":"choose","name":"x"}),
        json!({"operation":"choose","name":"","path":"/tmp"}),
        json!({"operation":"choose","name":0}),
        json!({"operation":"add","name":""}),
    ] {
        assert!(ChoiceRequest::parse(&value).is_err());
    }
    let g = gate();
    let same_port_other_gate = gate();
    let picker = picker(&g);
    assert!(picker
        .reserve(request(), permit(&same_port_other_gate))
        .is_err());
    let fixture = FolderPicker::new(g.clone(), PickerMode::Disabled);
    assert!(fixture.reserve(request(), permit(&g)).is_err());
    // Neither rejection may launch anything or reserve the real picker.
    let lease = picker.reserve(request(), permit(&g)).unwrap();
    assert!(picker.reserve(request(), permit(&g)).is_err());
    assert_eq!(
        lease
            .finish(Outcome::known(Ok(ChoiceReply(String::new()))))
            .unwrap()
            .into_json(),
        json!({"path":""})
    );
    picker.shutdown().unwrap();
    assert!(picker.reserve(request(), permit(&g)).is_err());
}
#[test]
fn fixed_backend_args_and_candidate_path_only() {
    // Type-check the real fixed entrypoint without opening a GUI.
    let _real_entry: fn(&FolderPicker, ChoiceRequest, OwnerPermit) -> Result<ChoiceReply> =
        FolderPicker::choose;
    #[cfg(target_os = "macos")]
    {
        let cmd = dialog_command().unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/osascript");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("-e"), std::ffi::OsStr::new(PROMPT)]
        );
    }
    let g = gate();
    let p = picker(&g);
    // UTF-8, lexical spelling, whitespace and internal newline stay exact;
    // only trailing CR/LF trimmed as the existing subprocess contract does.
    let candidate = "/tmp/синтетический проект\nfolder /";
    let mut cmd = printf(&format!("{candidate}\r\n\n"));
    assert_eq!(
        p.mock(request(), permit(&g), &mut cmd, Duration::from_secs(1))
            .unwrap()
            .into_json(),
        json!({"path":candidate})
    );
    // No directory resolution, existence check, creation or mount occurs.
    let absent = "/tmp/nonexistent-picker-synthetic-827a6428/leaf";
    assert_eq!(
        p.mock(
            request(),
            permit(&g),
            &mut printf(absent),
            Duration::from_secs(1)
        )
        .unwrap()
        .into_json(),
        json!({"path":absent})
    );
    let mut false_cmd = Command::new("/usr/bin/false");
    assert_eq!(
        p.mock(
            request(),
            permit(&g),
            &mut false_cmd,
            Duration::from_secs(1)
        )
        .unwrap()
        .into_json(),
        json!({"path":""})
    );
    assert_eq!(
        selected(ExitStatus::from_raw(1 << 8), vec![255])
            .unwrap()
            .into_json(),
        json!({"path":""})
    );
    assert!(selected(ExitStatus::from_raw(0), vec![255]).is_err());
    assert!(selected(ExitStatus::from_raw(0), b"relative".to_vec()).is_err());
    assert!(selected(ExitStatus::from_raw(0), b"/tmp/\0bad".to_vec()).is_err());
    assert_eq!(
        selected(ExitStatus::from_raw(0), Vec::new())
            .unwrap()
            .into_json(),
        json!({"path":""})
    );
    p.shutdown().unwrap();
}
#[test]
fn bounded_child_timeout_and_oversize_reap_then_allow_next_dialog() {
    let g = gate();
    let p = picker(&g);
    let t = Instant::now();
    let mut sleep = Command::new("/bin/sleep");
    sleep.arg("10");
    assert!(
        matches!(p.mock(request(),permit(&g),&mut sleep,Duration::from_millis(40)),Err(Error::Project(message)) if message==TIMEOUT.message())
    );
    assert!(t.elapsed() < Duration::from_secs(3));
    assert!(!p.lock().unwrap().active);
    assert!(p.lock().unwrap().uncertain.is_none());
    let mut yes = Command::new("/usr/bin/yes");
    yes.arg("fixed-synthetic-output");
    assert!(
        matches!(p.mock(request(),permit(&g),&mut yes,Duration::from_secs(2)),Err(Error::Project(message)) if message==OUTPUT_ERROR.message())
    );
    assert!(p.lock().unwrap().uncertain.is_none());
    assert_eq!(
        p.mock(
            request(),
            permit(&g),
            &mut printf("/tmp/fixed"),
            Duration::from_secs(1)
        )
        .unwrap()
        .into_json(),
        json!({"path":"/tmp/fixed"})
    );
    p.shutdown().unwrap();
}
#[test]
fn cancellation_during_one_active_dialog_and_shutdown_no_further_admission() {
    let g = gate();
    let p = Arc::new(picker(&g));
    let worker = p.clone();
    let owner = permit(&g);
    let (tx, rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let lease = worker.reserve(request(), owner).unwrap();
        let mut child = Command::new("/bin/sleep");
        child.arg("10");
        let mut announced = false;
        let outcome = execute_with(
            &mut child,
            &worker.cancel,
            Duration::from_secs(10),
            |child| {
                let status = child.try_wait()?;
                if status.is_none() && !announced {
                    // Actual direct child now known running. Shutdown below
                    // tests real cancellation/reap, not just pre-spawn cancel.
                    tx.send(()).unwrap();
                    announced = true;
                }
                Ok(status)
            },
            cleanup,
        );
        lease.finish(outcome)
    });
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(p.reserve(request(), permit(&g)).is_err());
    p.shutdown().unwrap();
    assert!(
        matches!(thread.join().unwrap(),Err(Error::Project(message)) if message==CANCELED.message())
    );
    assert!(!p.lock().unwrap().active);
    assert!(p.lock().unwrap().uncertain.is_none());
    assert!(p.reserve(request(), permit(&g)).is_err());
}
#[test]
fn simulated_lost_wait_never_signals_or_trusts_output() {
    let cancel = AtomicBool::new(false);
    let mut waits = 0;
    let mut cleanup_calls = 0;
    let mut cmd = Command::new("/usr/bin/true");
    let mut result = execute_with(
        &mut cmd,
        &cancel,
        Duration::from_secs(2),
        |child| {
            waits += 1;
            let mut status = 0;
            let pid = i32::try_from(child.id()).unwrap();
            // Simulate exact direct-child ownership already lost. The test
            // reaps this fixed local child only, leaving no live process.
            assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
            let e = child.try_wait().unwrap_err();
            assert_eq!(e.raw_os_error(), Some(libc::ECHILD));
            Err(e)
        },
        |_| {
            cleanup_calls += 1;
            Err(Error::Invalid)
        },
    );
    assert!(matches!(result.result, Err(Error::State(_))));
    assert_eq!(waits, 1);
    assert_eq!(cleanup_calls, 0);
    assert!(result.uncertain.take().is_some());
}

#[test]
fn skill_picker_fixed_prompts_and_private_selection() {
    use crate::skills_bridge::SkillSourceKind::*;
    #[cfg(target_os = "macos")]
    for (kind, script) in [(Directory, SKILL_DIRECTORY_PROMPT), (Zip, SKILL_ZIP_PROMPT)] {
        let cmd = skill_dialog_command(kind).unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/osascript");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("-e"), std::ffi::OsStr::new(script)]
        );
    }
    let cancel = SkillSelection::synthetic_reply(String::new(), Directory)
        .err()
        .unwrap();
    assert_eq!(skill_picker_error(&cancel), Some((409, "cancelled")));
    assert_eq!(skill_picker_error(&TIMEOUT), Some((408, "timeout")));
    assert!(SkillSelection::synthetic_reply("/tmp".to_owned(), Directory).is_err());
    assert!(SkillSelection::synthetic_reply(
        "/tmp/
!"
        .to_owned(),
        Directory
    )
    .is_err());
    // Shared project and skills GUI reservation: no child launched.
    let g = gate();
    let picker = picker(&g);
    let lease = picker.reserve(request(), permit(&g)).unwrap();
    assert!(picker.reserve_dialog().is_err());
    lease
        .finish(Outcome::known(Ok(ChoiceReply(String::new()))))
        .unwrap();
    let lease = picker.reserve_dialog().unwrap();
    assert!(picker.reserve(request(), permit(&g)).is_err());
    lease
        .finish(Outcome::known(Ok(ChoiceReply(String::new()))))
        .unwrap();
    picker.shutdown().unwrap();
    assert!(picker.reserve_dialog().is_err());
}

#[test]
fn mcp_catalog_manifest_picker_fixed_and_pinned() {
    #[cfg(target_os = "macos")]
    {
        let cmd = mcp_manifest_command().unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/osascript");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            vec![
                std::ffi::OsStr::new("-e"),
                std::ffi::OsStr::new(MCP_MANIFEST_PROMPT)
            ]
        );
    }
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).unwrap();
    let dir = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join(format!("lyra-manifest-test-{}", crate::hex(&random)));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let path = dir.join("manifest.json");
    fs::write(&path, b"{}").unwrap();
    let select =
        || McpManifestSelection::from_reply(ChoiceReply(format!("{}!", path.display()))).unwrap();
    assert_eq!(select().read().unwrap(), b"{}");
    let selection = select();
    fs::rename(&path, dir.join("old.json")).unwrap();
    fs::write(&path, b"{}").unwrap();
    assert!(selection.read().is_err());
    fs::write(&path, vec![0; MANIFEST_LIMIT + 1]).unwrap();
    assert!(McpManifestSelection::from_reply(ChoiceReply(format!("{}!", path.display()))).is_err());
    assert_eq!(
        skill_picker_error(
            &McpManifestSelection::from_reply(ChoiceReply(String::new()))
                .err()
                .unwrap()
        ),
        Some((409, "cancelled"))
    );
}
