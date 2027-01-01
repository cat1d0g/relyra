//! Trusted stopped-owner fixture only. Fresh process-local socket pair, fixed
//! synthetic bytes (not a shell), no VM/process/bootstrap/provider/host path.
use super::{ConsoleInputGate, CurrentConsole, InputRequest};
use crate::{
    desktop_authority::{LocalGate, OwnerPermit},
    error::{Error, Result},
    owner::fixture::encode_base64,
    state::StateRoot,
};
use lyra_runtime_core::console_session::{input_writer::owner_input_fixture_pair, ConsoleSession};
use serde_json::{json, Value};
use std::{
    io::{ErrorKind, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
const NAME: &str = "lyra-qemu-fixture-console";
const UNAVAILABLE: Error = Error::State("Synthetic console unavailable");
const STALE: Error = Error::Project("Сеанс терминала устарел");

struct Echo {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<std::io::Result<()>>>,
}
pub(crate) struct SyntheticConsole {
    owner: LocalGate,
    state: Arc<StateRoot>,
    session: Arc<ConsoleSession>,
    generation: [u8; 16],
    terminal: String,
    gate: ConsoleInputGate<[u8; 16]>,
    echo: Mutex<Echo>,
}
impl SyntheticConsole {
    pub(crate) fn open(owner: LocalGate, state: Arc<StateRoot>) -> Result<Self> {
        state.verify()?;
        // The enclosing fixture mode already verifies trusted bundle and
        // supervisor. Independently refuse nonfixture state here.
        let root = state.path();
        let parent = root.parent().ok_or(UNAVAILABLE)?;
        if root.file_name().and_then(|n| n.to_str()) != Some("state")
            || parent.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
            || !parent
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.starts_with("lyra-native-owner-fixture-"))
        {
            return Err(UNAVAILABLE);
        }
        let mut generation = [0; 16];
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut generation).map_err(|_| UNAVAILABLE)?;
        getrandom::getrandom(&mut nonce).map_err(|_| UNAVAILABLE)?;
        let terminal = crate::hex(&nonce);
        let (session, mut peer) = owner_input_fixture_pair()?;
        peer.set_read_timeout(Some(Duration::from_millis(100)))?;
        peer.set_write_timeout(Some(Duration::from_millis(100)))?;
        let session = Arc::new(session);
        let gate = ConsoleInputGate::new(
            owner.clone(),
            true,
            NAME.into(),
            terminal.clone(),
            generation,
            session.clone(),
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::Builder::new()
            .name("lyra-synthetic-console-echo".into())
            .spawn(move || {
                let mut bytes = [0; 8192];
                while !stopping.load(Ordering::Acquire) {
                    match peer.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(n) => peer.write_all(&bytes[..n])?,
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::TimedOut
                                    | ErrorKind::WouldBlock
                                    | ErrorKind::Interrupted
                            ) =>
                        {
                            continue
                        }
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            })?;
        let this = Self {
            owner,
            state,
            session,
            generation,
            terminal,
            gate,
            echo: Mutex::new(Echo {
                stop,
                worker: Some(worker),
            }),
        };
        this.state.verify()?;
        Ok(this)
    }
    pub(crate) fn operation(&self, data: Value, permit: OwnerPermit) -> Result<Value> {
        if !Arc::ptr_eq(&self.owner.0, &permit.gate) {
            return Err(UNAVAILABLE);
        }
        self.state.verify()?;
        if self.session.is_closed() {
            return Err(UNAVAILABLE);
        }
        let fields = data.as_object().ok_or(Error::Invalid)?;
        if data["name"].as_str() != Some(NAME) {
            return Err(STALE);
        }
        match data["operation"].as_str() {
            Some("qemu-console-open") if fields.len() == 2 => Ok(json!({"terminal":self.terminal})),
            Some("qemu-console-output") if fields.len() == 4 => {
                if data["terminal"].as_str() != Some(self.terminal.as_str()) {
                    return Err(STALE);
                }
                let cursor = data["cursor"].as_u64().ok_or(Error::Invalid)?;
                let snapshot = self.session.snapshot(cursor)?;
                self.state.verify()?;
                Ok(
                    json!({"output":encode_base64(&snapshot.output),"cursor":snapshot.cursor,"lost":snapshot.lost,"exit":snapshot.exit}),
                )
            }
            Some("qemu-console-input") => {
                let request = InputRequest::parse(&data)?;
                // No arbitrary input or command in this stopped fixture.
                if !matches!(
                    request.text.as_str(),
                    "test-A" | "test-B" | "φ\0\x1b\n" | ""
                ) {
                    return Err(Error::Invalid);
                }
                // Synthetic owner retains exactly one generation. No VM,
                // trusted bootstrap or any writer except this retained gate.
                let current = CurrentConsole {
                    name: NAME,
                    terminal: &self.terminal,
                    generation: &self.generation,
                    session: &self.session,
                    busy: false,
                };
                let ticket = self.gate.prepare(request, &permit, current)?;
                ticket.send()?;
                if let Err(e) = self.state.verify() {
                    self.gate.retire();
                    return Err(e);
                }
                Ok(json!({"ok":true}))
            }
            _ => Err(Error::Invalid),
        }
    }
    pub(crate) fn shutdown(&self) -> Result<()> {
        self.gate.retire();
        let mut echo = self.echo.lock().map_err(|_| UNAVAILABLE)?;
        echo.stop.store(true, Ordering::Release);
        self.session.close();
        if let Some(worker) = echo.worker.take() {
            worker
                .join()
                .map_err(|_| UNAVAILABLE)?
                .map_err(|_| UNAVAILABLE)?;
        }
        Ok(())
    }
}
impl Drop for SyntheticConsole {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
