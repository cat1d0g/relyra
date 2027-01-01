// Included in the one native VmPool only by the disposable compile/test
// driver. Fixed synthetic project and fresh offline SSH guest, no actual
// provider/Paseo CLI, network, account, tool execution other than fixed
// stock system version/free-space observations, or production state.
pub(crate) fn run_management_diagnostics_fixture(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: &Path,
) -> Result<()> {
    use crate::owner::management_diagnostics::{
        bundle_status,
        guest_status::ToolGroup,
        project_preview::{PreparedPreview, PreviewGate},
    };
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let guard = super::fixture::guard(root, protected, assets)?;
    let state = std::sync::Arc::new(crate::state::StateRoot::open(root, source, home)?);
    let supervisor = DirectSupervisor::from_fixture(&state, guard)?;
    let store = VmStore::new(
        state.clone(),
        home.to_owned(),
        vec![protected.to_owned()],
        false,
        false,
    )?;
    let fixture = root.parent().ok_or(Error::Invalid)?;
    let project = fixture.join("project");
    let mut index = crate::projects::Index::load(&state, home)?;
    let key = index.add(
        &state,
        home,
        protected,
        project.to_str().ok_or(Error::Invalid)?,
    )?;
    let gate = PreviewGate::default();
    let filters = json!({"gitignore":true,"lyraignore":true,"private":true});
    let preview = PreparedPreview::capture(&store, &supervisor, &key, &filters, &gate)?;
    assert!(PreparedPreview::capture(&store, &supervisor, &key, &filters, &gate).is_err());
    let result = preview.scan()?;
    assert_eq!(
        crate::strict_json::parse(&result).map_err(|_| Error::Invalid)?,
        json!({"count":3,"files":[".gitignore","public","sub/ok.txt"]})
    );
    let stale_preview = PreparedPreview::capture(&store, &supervisor, &key, &filters, &gate)?;
    index.shared(&state, &key, true)?;
    assert!(stale_preview.scan().is_err());
    index.shared(&state, &key, false)?;
    assert!(!bundle_status::ready(
        &state,
        bundle_status::Architecture::parse(
            HostTarget::current().map_err(Error::Project)?.cloud_arch
        )
        .ok_or(Error::Invalid)?
    ));
    let relay = super::fixture::reviewed_relay(assets)?;
    let mut pool =
        LivePool::from_stopped_pool(VmPool::load(store, Registry::default())?, supervisor)?
            .with_ssh_fixture()?;
    let vm = "lyra-qemu-management-fixture";
    pool.stopped_pool(vm)?.create(
        CreateVm {
            name: vm.into(),
            projects: json!([]),
            network: Network::requested(json!("offline"))?,
            hardware: Hardware::defaults(false, false).update(
                1024,
                1,
                "utc".into(),
                false,
                false,
                None,
            )?,
            disk_gib: 6,
        },
        &relay,
    )?;
    pool.stopped_pool(vm)?.configure_hardware(
        vm,
        HardwareChange {
            memory: 1024,
            cpus: Some(1),
            region: Some("utc".into()),
            ssh: true,
            bridge: false,
            profile: None,
        },
    )?;
    pool.start_offline(vm)?;
    // Exact private transport receipt retained only until confirmed group
    // cleanup. Abnormal harness may not sweep arbitrary /tmp paths.
    let vm_entry = pool.live.get(vm).ok_or(UNKNOWN)?;
    let owned = vm_entry.transport.as_ref().ok_or(UNKNOWN)?;
    let mut receipt = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(fixture.join("diagnostic-transport.json"))?;
    receipt.write_all(
        json!({"path":owned.path,"dev":owned.identity.0,"ino":owned.identity.1})
            .to_string()
            .as_bytes(),
    )?;
    receipt.sync_all()?;
    let handle = vm_entry.handle.clone();
    let checked = (|| -> Result<()> {
        let resource = pool
            .live
            .get_mut(vm)
            .and_then(|v| v.ssh.as_mut())
            .ok_or(UNKNOWN)?;
        for (group, allowed) in [
            (ToolGroup::Tools, &["git", "curl", "rg"][..]),
            (
                ToolGroup::Extras,
                &["jq", "fdfind", "tree", "unzip", "make"][..],
            ),
        ] {
            let observed =
                resource.diagnostic_tools(&mut pool.pool.qmp, &pool.pool.store, &handle, group)?;
            let missing = observed["missing"].as_array().ok_or(Error::Invalid)?;
            assert!(missing
                .iter()
                .all(|n| n.as_str().is_some_and(|s| allowed.contains(&s))));
            assert_eq!(observed["installed"], missing.is_empty());
            assert!(observed["free_mib"].as_u64().unwrap_or(0) > 0);
        }
        // Explicit absence check first; no actual Paseo process/CLI may
        // execute in this fixture proof. Installed/running branch synthetic.
        let observed =
            resource.diagnostic_fixture_paseo(&mut pool.pool.qmp, &pool.pool.store, &handle)?;
        assert_eq!(
            observed,
            json!({"installed":false,"version":"","running":false,"address":format!("ssh://{vm}")})
        );
        let other =
            pool.pool
                .qmp
                .direct_smoke(&state, &pool.supervisor, "lyra-qemu-diagnostic-other")?;
        let denied = resource
            .diagnostic_tools(
                &mut pool.pool.qmp,
                &pool.pool.store,
                &other,
                ToolGroup::Tools,
            )
            .is_err();
        pool.pool.qmp.direct_abort(&state, &other)?;
        assert!(denied);
        // Only disposable pin bytes; no private key contents read. Restore
        // original receipt but this old bound generation remains invalid.
        let port = pool
            .pool
            .records
            .get(vm)
            .ok_or(UNKNOWN)?
            .ssh_port
            .ok_or(Error::Invalid)?;
        let wrong = state.ssh_public(vm)?;
        let saved = state
            .read(&format!("vms/{vm}/ssh/guest-host.pub"))?
            .ok_or(Error::Invalid)?;
        let actual = std::str::from_utf8(&saved)
            .map_err(|_| Error::Invalid)?
            .trim();
        assert_ne!(actual, wrong);
        state.ssh_pin(vm, port, &wrong)?;
        let denied = resource
            .diagnostic_tools(
                &mut pool.pool.qmp,
                &pool.pool.store,
                &handle,
                ToolGroup::Tools,
            )
            .is_err();
        state.ssh_pin(vm, port, actual)?;
        assert!(denied);
        assert!(resource
            .diagnostic_fixture_paseo(&mut pool.pool.qmp, &pool.pool.store, &handle)
            .is_err());
        println!("actual fixed local SSH tools/extras and uninstalled Paseo diagnostics, stale generation and changed/restored pin denied");
        Ok(())
    })();
    // Native live pool owns exact QEMU and all console/SSH children. Stop
    // before removing VM state. On errors Drop retains supervisor fence.
    pool.stop(vm)?;
    checked?;
    assert!(pool.pool.qmp.direct_empty());
    pool.stopped_pool(vm)?.remove(vm)?;
    assert!(!root.join("vms").join(vm).exists());
    println!("exact bounded SSH/project diagnostic fixture cleanup verified");
    Ok(())
}
