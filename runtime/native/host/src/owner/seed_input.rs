// Included in provision.rs; the fixed helper and in-process VM service share this single implementation of the existing seed publication preparation.
fn validate_seed_stage(stage: &Path) -> Result<()> {
    safe_dir(stage)?;
    if !stage
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|v| v.starts_with("mount-update-"))
    {
        return Err(invalid());
    }
    let vm = stage.parent().ok_or_else(invalid)?;
    safe_dir(vm)?;
    if !vm
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(crate::vm_registry::valid_vm_name)
    {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn seed_from_document(stage: &Path, input: &Value) -> Result<()> {
    seed_document_with_fixture(stage, input, None)
}
/// Separate typed fixture entry. Generic worker schema cannot inject a
/// binary: this capability originates only in reviewed pinned bundle bytes.
pub(crate) fn seed_status_fixture(
    stage: &Path,
    input: &Value,
    asset: &crate::release_bundle::ReviewedStatusFilter,
) -> Result<()> {
    if input["create"] != true {
        return Err(invalid());
    }
    seed_document_with_fixture(stage, input, Some(asset))
}
fn seed_document_with_fixture(
    stage: &Path,
    input: &Value,
    status: Option<&crate::release_bundle::ReviewedStatusFilter>,
) -> Result<()> {
    validate_seed_stage(stage)?;
    let target = stage.join("seed-data");
    if input["create"].as_bool().ok_or_else(invalid)? {
        let (meta, user, shares) = render(input, status)?;
        mkdir(&target)?;
        new_file(&target.join("meta-data"), meta.as_bytes(), 0o644)?;
        new_file(&target.join("user-data"), user.as_bytes(), 0o600)?;
        let network = if input["network"] == "offline" && !input["ssh"].is_null() {
            lyra_runtime_core::vm_seed::LOCAL_SSH_NETWORK
        } else { NETWORK };
        new_file(&target.join("network-config"), network.as_bytes(), 0o644)?;
        new_file(&target.join("lyra-shares.json"), shares.as_bytes(), 0o644)?;
    } else {
        checked_shares(&input["shares"])?;
        let source = stage.parent().ok_or_else(invalid)?.join("seed-data");
        let source = pinned_source(&source)?;
        mkdir(&target)?;
        for name in ["meta-data", "network-config", "user-data"] {
            copy_input(&source, name, &target.join(name), name == "user-data")?;
        }
        new_file(
            &target.join("lyra-shares.json"),
            py_json(&input["shares"]).as_bytes(),
            0o644,
        )?;
    }
    iso(&target, &stage.join("seed.iso"))
}
