// Fixed synthetic guest witness, only in explicit disposable local network
// fixture. No user/agent shell text, target, payload, port or path parameter.
use crate::{
    error::{Error, Result},
    owner::fixture::encode_base64,
};
use lyra_runtime_core::console_session::ConsoleSession;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Probe {
    Once,
    Hold,
}
const ONCE: &str = r#"import socket
try:
    with socket.create_connection(('198.51.100.42',4242),timeout=4) as s:
        b=s.recv(1)
        if b in (b'A',b'B'): print('LYRA_NET_PROBE_'+b.decode(),flush=True)
        else: print('LYRA_NET_BLOCKED',flush=True)
except OSError: print('LYRA_NET_BLOCKED',flush=True)
"#;
const HOLD: &str = r#"import socket
try:
    with socket.create_connection(('198.51.100.42',4242),timeout=4) as s:
        b=s.recv(1)
        if b not in (b'A',b'B'): raise OSError('synthetic handshake')
        print('LYRA_NET_HELD_'+b.decode(),flush=True)
        s.settimeout(12)
        try:
            if s.recv(1)==b'': print('LYRA_NET_REVOKED',flush=True)
            else: print('LYRA_NET_UNEXPECTED',flush=True)
        except (ConnectionResetError,BrokenPipeError): print('LYRA_NET_REVOKED',flush=True)
        except OSError: print('LYRA_NET_UNEXPECTED',flush=True)
except OSError: print('LYRA_NET_BLOCKED',flush=True)
"#;
pub(crate) fn send(console: &ConsoleSession, probe: Probe) -> Result<u64> {
    if console.is_closed() {
        return Err(Error::Project("Synthetic gateway console unavailable"));
    }
    let script = match probe {
        Probe::Once => ONCE,
        Probe::Hold => HOLD,
    };
    // Fixed reviewed command only; markers are not literal in the echoed
    // serial command because the fixed script itself is base64 encoded.
    let cursor = console.cursor()?;
    let command = format!(
        "python3 -c \"import base64;exec(base64.b64decode('{}'))\"\n",
        encode_base64(script.as_bytes())
    );
    console.send(&command, Some(Instant::now() + Duration::from_secs(8)))?;
    Ok(cursor)
}
