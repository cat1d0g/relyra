//! Explicit live plain offline console probe fixture. Move the one actual
//! serial session out of all existing trusted writer paths into this
//! retained owner gate; no boot scripts, arbitrary text, SSH, mounts,
//! gateway, agent or process authority. Read access via old console view.
use super::*;
use crate::{
    desktop_authority::{
        console_input::{ConsoleInputGate, CurrentConsole, InputRequest, InputTicket},
        LocalGate, OwnerPermit,
    },
    error::{Error, Result},
};
use lyra_runtime_core::console_session::{Marker, MarkerResult};

const UNAVAILABLE: Error = Error::Project("Synthetic live console fixture unavailable");
const NOT_READY: Error = Error::Project("Guest serial prompt not ready");
pub(crate) struct LiveConsoleInput<G> {
    session: Arc<ConsoleSession>,
    gate: ConsoleInputGate<G>,
    attempted: bool,
}
impl<G: Eq> LiveConsoleInput<G> {
    pub(super) fn new(
        owner: LocalGate,
        name: String,
        terminal: String,
        generation: G,
        session: ConsoleSession,
    ) -> Result<Self> {
        let session = Arc::new(session);
        let gate = ConsoleInputGate::new(owner, true, name, terminal, generation, session.clone())?;
        Ok(Self {
            session,
            gate,
            attempted: false,
        })
    }
    fn prepare(
        &mut self,
        request: InputRequest,
        permit: &OwnerPermit,
        name: &str,
        terminal: &str,
        generation: &G,
    ) -> Result<InputTicket<G>> {
        if self.attempted || !request.is_live_fixture_probe() {
            return Err(UNAVAILABLE);
        }
        // This fixture has no other writer. Before this one admission,
        // require the real freshly booted shell prompt on this exact
        // session; bounded short check while the owner lock is held.
        if self
            .session
            .wait(
                Marker::ShellPrompt,
                0,
                Instant::now() + Duration::from_millis(5),
            )
            .ok()
            != Some(MarkerResult::Found)
        {
            return Err(NOT_READY);
        }
        let current = CurrentConsole {
            name,
            terminal,
            generation,
            session: &self.session,
            busy: false,
        };
        let ticket = self.gate.prepare(request, permit, current)?;
        // Reserve once before releasing the owner lock. Lost response or
        // write failure is never authorization to replay the fixture.
        self.attempted = true;
        Ok(ticket)
    }
}
impl<G> LiveConsoleInput<G> {
    pub(super) fn session(&self) -> &ConsoleSession {
        self.session.as_ref()
    }
    pub(super) fn retire_close(&self) {
        // Queue denied first, exact old Arc shutdown wakes bounded writer
        // and reader. Already admitted bytes cannot be recalled.
        self.gate.retire();
        self.session.close();
    }
}
impl<G> Drop for LiveConsoleInput<G> {
    fn drop(&mut self) {
        self.retire_close();
    }
}
impl LivePool {
    pub(super) fn plain_console_scope(&self) -> Result<()> {
        if self.raw_fixture.is_some()
            || self.dynamic_repo.is_some()
            || self.resources_fixture.is_some()
            || self.fixed_shell.is_some()
            || self.skills_fixture
            || self.path_fixture
            || self.ssh_fixture
            || self.network_fixture.is_some()
            || self.pool.store.fixture_skills()
        {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }
    pub(crate) fn bind_live_console_fixture(&mut self, gate: LocalGate) -> Result<()> {
        self.supervisor.verify(&self.state())?;
        self.plain_console_scope()?;
        if self.live_console_owner.is_some() || !self.live.is_empty() {
            return Err(UNAVAILABLE);
        }
        self.live_console_owner = Some(gate);
        Ok(())
    }
    pub(crate) fn prepare_live_console_probe(
        &mut self,
        request: InputRequest,
        permit: &OwnerPermit,
    ) -> Result<InputTicket<DirectHandle>> {
        self.plain_console_scope()?;
        if self.live_console_owner.is_none() {
            return Err(UNAVAILABLE);
        }
        let name = request.vm_name().to_owned();
        if self.pool.leases.contains_key(&name) {
            return Err(BUSY);
        }
        let state = self.state();
        self.supervisor.verify(&state)?;
        self.reap(&name)?;
        let vm = self.live.get_mut(&name).ok_or(UNKNOWN)?;
        if vm.kind != LiveKind::Disk
            || vm.uncertain
            || vm.mount_authority_lost
            || vm.console.is_some()
            || vm.ssh.is_some()
            || vm.files.is_some()
            || vm.bridge.is_some()
            || vm.gateway.is_some()
            || vm.network.is_some()
            || vm.dynamic_checkout.is_some()
        {
            return Err(UNAVAILABLE);
        }
        if !self.pool.qmp.owner_has_vm(&state, &name)
            || !self
                .pool
                .qmp
                .direct_status(&state, &vm.handle)?
                .eq_ignore_ascii_case("running")
        {
            return Err(UNAVAILABLE);
        }
        vm.mount_plan
            .as_ref()
            .ok_or(UNAVAILABLE)?
            .revalidate(&self.pool.store)?;
        vm.input_console.as_mut().ok_or(UNAVAILABLE)?.prepare(
            request,
            permit,
            &name,
            &vm.terminal,
            &vm.handle,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_authority::console_input::LIVE_FIXTURE_PROBE;
    use crate::desktop_authority::BrowserHeaders;
    use lyra_runtime_core::console_session::input_writer::owner_input_fixture_pair;
    use std::io::{ErrorKind, Read, Write};
    const NAME: &str = "lyra-qemu-test";
    const TERMINAL: &str = "0123456789abcdef0123456789abcdef";
    fn owner(gate: &LocalGate) -> OwnerPermit {
        gate.owner(
            "/api/project",
            &BrowserHeaders {
                host: Some(b"127.0.0.1:40001"),
                origin: Some(b"http://127.0.0.1:40001"),
                browser: Some(b"browser-test"),
                owner: Some(b"owner-test"),
            },
            b"browser-test",
            b"owner-test",
        )
        .unwrap()
    }
    fn data(text: &str) -> InputRequest {
        InputRequest::parse(
            &json!({"operation":"qemu-console-input","name":NAME,"terminal":TERMINAL,"text":text}),
        )
        .unwrap()
    }
    #[test]
    fn actual_socket_prompt_and_exact_one_shot_before_close() {
        let (session, mut peer) = owner_input_fixture_pair().unwrap();
        let local = LocalGate::new(40001).unwrap();
        let permitted = owner(&local);
        let sibling = owner(&LocalGate::new(40001).unwrap());
        let mut resource =
            LiveConsoleInput::new(local, NAME.into(), TERMINAL.into(), 1u64, session).unwrap();
        peer.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &1)
            .is_err());
        peer.write_all(b"ubuntu@fixture:~$ ").unwrap();
        assert_eq!(
            resource
                .session()
                .wait(
                    Marker::ShellPrompt,
                    0,
                    Instant::now() + Duration::from_secs(2)
                )
                .unwrap(),
            MarkerResult::Found
        );
        assert!(resource
            .prepare(data("not admitted"), &permitted, NAME, TERMINAL, &1)
            .is_err());
        assert!(resource
            .prepare(data(LIVE_FIXTURE_PROBE), &sibling, NAME, TERMINAL, &1)
            .is_err());
        assert!(resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &2)
            .is_err());
        assert!(!LIVE_FIXTURE_PROBE.contains("LYRA_CONSOLE_FIXTURE_OK"));
        let ticket = resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &1)
            .unwrap();
        assert!(resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &1)
            .is_err());
        ticket.send().unwrap();
        let mut bytes = vec![0; LIVE_FIXTURE_PROBE.len()];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, LIVE_FIXTURE_PROBE.as_bytes());
        assert!(matches!(
            peer.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut
        ));
        resource.retire_close();
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        assert!(resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &1)
            .is_err());
    }
    #[test]
    fn retired_pending_ticket_cannot_deliver() {
        let (session, mut peer) = owner_input_fixture_pair().unwrap();
        let local = LocalGate::new(40001).unwrap();
        let permitted = owner(&local);
        let mut resource =
            LiveConsoleInput::new(local, NAME.into(), TERMINAL.into(), 1u64, session).unwrap();
        peer.write_all(b"ubuntu@fixture:~$ ").unwrap();
        resource
            .session()
            .wait(
                Marker::ShellPrompt,
                0,
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap();
        let ticket = resource
            .prepare(data(LIVE_FIXTURE_PROBE), &permitted, NAME, TERMINAL, &1)
            .unwrap();
        resource.retire_close();
        assert!(ticket.send().is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}
