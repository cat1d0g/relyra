//! Fixture-only binding; actual descriptor/pin primitive is shared with
//! ordinary readonly diagnostics, not duplicated.
use crate::error::Result;
pub(super) use crate::qmp_registry::local_ssh_read::Identity;
use std::process::Command;
pub(super) trait FixtureCommands {
    fn diagnostic_command(
        &self,
        query: crate::owner::management_diagnostics::guest_status::GuestQuery,
    ) -> Result<Command>;
    fn status_fixture_command(
        &self,
        query: crate::owner::management_diagnostics::status_fixture::StatusProbe,
        digest: [u8; 32],
    ) -> Result<Command>;
    fn archive_fixture_command(&self) -> Result<Command>;
}
impl FixtureCommands for Identity {
    fn diagnostic_command(
        &self,
        query: crate::owner::management_diagnostics::guest_status::GuestQuery,
    ) -> Result<Command> {
        self.fixed_command(query.command())
    }
    fn status_fixture_command(
        &self,
        query: crate::owner::management_diagnostics::status_fixture::StatusProbe,
        digest: [u8; 32],
    ) -> Result<Command> {
        self.fixed_command(&query.command(digest))
    }
    fn archive_fixture_command(&self) -> Result<Command> {
        self.fixed_command("/usr/bin/sha256sum")
    }
}
