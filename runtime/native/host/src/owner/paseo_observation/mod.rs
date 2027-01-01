//! Explicit synthetic owner observation fixture plus isolated SDK adapter tests.
//! No real Paseo daemon transport linked in the native owner fixture.
pub(crate) mod fixture_admission;
mod receipts;
#[cfg(test)]
mod snapshot;
#[cfg(test)]
mod transport;
#[cfg(test)]
pub(crate) use receipts::{
    AgentObservation, ChatStatus, HostStatus, Observation, Query, Role, ScopeKind,
};
#[cfg(test)]
pub(crate) use snapshot::{ReviewedDigests, ReviewedSdk};
#[cfg(test)]
pub(crate) use transport::Runner;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn fixture_shell_receipt(
    vm: &str,
    parent: &str,
    project_key: &str,
    project_root: &str,
    pin: &str,
    raw: &[u8],
) -> crate::error::Result<serde_json::Value> {
    let q = receipts::Query::scope(
        receipts::ScopeKind::Shell,
        vm,
        parent,
        project_key,
        project_root,
        Some(pin),
    )?;
    match receipts::parse(&q, raw)? {
        receipts::Observation::Shell(s) => Ok(s.legacy_receipt()),
        _ => Err(crate::error::Error::Invalid),
    }
}
