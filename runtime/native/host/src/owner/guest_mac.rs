//! Optional, owner-private NIC observations. Keep the cache separate from
//! launch settings: a cached value must never configure the actual adapter.
use super::vm_store::RegisteredVm;
use crate::{
    error::{Error, Result},
    state::StateRoot,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Use the existing private VM image cache so older launchers can ignore it.
const CACHE: &str = "cache/images/.guest-macs-v1.json";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Observation {
    directory: (u64, u64),
    seed: (u64, u64),
    address: String,
    estimated: bool,
}

fn load(state: &StateRoot) -> Result<BTreeMap<String, Observation>> {
    state.owner_vm_cache()?;
    let Some(bytes) = state.read(CACHE)? else {
        return Ok(BTreeMap::new());
    };
    let entries: BTreeMap<String, Observation> =
        serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if entries.len() > 128
        || entries.iter().any(|(name, entry)| {
            !crate::vm_registry::valid_vm_name(name)
                || entry.address.len() != 17
                || !entry
                    .address
                    .split(':')
                    .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(Error::Invalid);
    }
    Ok(entries)
}

pub(super) fn cached(state: &StateRoot, vm: &RegisteredVm) -> Option<(String, bool)> {
    let entry = load(state).ok()?.remove(&vm.name)?;
    (entry.directory == vm.dir
        && state.owner_vm_identity(&vm.name).ok()? == vm.dir
        && state.owner_vm_file_ids(&vm.name).ok()?[2] == entry.seed)
        .then_some((entry.address, entry.estimated))
}

pub(super) fn remember(
    state: &StateRoot,
    vm: &RegisteredVm,
    address: String,
    estimated: bool,
) -> Result<()> {
    if state.owner_vm_identity(&vm.name)? != vm.dir {
        return Err(Error::Invalid);
    }
    let fresh = Observation {
        directory: vm.dir,
        seed: state.owner_vm_file_ids(&vm.name)?[2],
        address,
        estimated,
    };
    let mut entries = load(state)?;
    if entries.get(&vm.name) == Some(&fresh) {
        return Ok(());
    }
    let names = state.vm_names()?;
    entries.retain(|name, _| names.contains(name));
    entries.insert(vm.name.clone(), fresh);
    if entries.len() > 128 {
        return Err(Error::Invalid);
    }
    state.write(
        CACHE,
        &serde_json::to_vec(&entries).map_err(|_| Error::Invalid)?,
    )
}

pub(super) fn forget(state: &StateRoot, name: &str) -> Result<()> {
    let mut entries = load(state)?;
    if entries.remove(name).is_some() {
        state.write(
            CACHE,
            &serde_json::to_vec(&entries).map_err(|_| Error::Invalid)?,
        )?;
    }
    Ok(())
}
