//! The existing desktop pairing/capability domain, without HTTP listener,
//! state storage, approval execution or guest authority. The trusted owner
//! supplies its actual browser and owner tokens to the exact local gate.
use serde::Deserialize;
use std::{
    sync::{
        atomic::{compiler_fence, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub const PAIRING_AGE: Duration = Duration::from_secs(120);
pub const SMALL_BODY: usize = 4096;
pub const LARGE_BODY: usize = 131_072;
const LOCAL_PORT: u16 = 8765;
const DESKTOP_PATH: &str = "/api/paseo-command";
const OWNER_PATH: &str = "/api/project";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionError {
    InvalidGate,
    Denied,
    Entropy,
    SecretCollision,
    Closed,
    Poisoned,
}
pub type Result<T> = std::result::Result<T, SessionError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Shell,
    Lyra,
}
/// Recognize only the existing exact pair request shapes. An unrelated or
/// malformed object belongs to the authenticated desktop operation parser,
/// not a pairing attempt or a scope upgrade.
pub fn pairing_scope(body: &serde_json::Value) -> Option<Scope> {
    let object = body.as_object()?;
    if object.len() != 1 {
        return None;
    }
    match object.get("op")?.as_str()? {
        "pair" => Some(Scope::Shell),
        "pair-lyra" => Some(Scope::Lyra),
        _ => None,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerPairAction {
    Issue,
    Revoke,
}
impl OwnerPairAction {
    pub fn parse(body: &serde_json::Value) -> Option<Self> {
        let object = body.as_object()?;
        if object.len() != 2 || !object.get("name")?.as_str()?.is_empty() {
            return None;
        }
        match object.get("operation")?.as_str()? {
            "desktop-approvals-pair" => Some(Self::Issue),
            "desktop-approvals-revoke" => Some(Self::Revoke),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthorityMode {
    /// Existing explicit disposable native resources fixture, shell only.
    ShellFixture,
    /// Existing ordinary owner behavior; not a new endpoint or permission.
    FullOwner,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Darwin,
    Other,
}

/// HTTP layer has already parsed the URI and headers. Keep the existing
/// separate exact raw target and parsed owner path (queries are not desktop).
#[derive(Clone)]
pub struct LocalGate(Arc<GateIdentity>);
struct GateIdentity {
    port: u16,
    host: String,
    origin: String,
}
/// A short lived, non-serializable permit produced by the existing owner gate.
pub struct OwnerPermit {
    gate: Arc<GateIdentity>,
}
/// This checks request origin/path only, not the presented desktop secret.
pub struct DesktopPermit {
    gate: Arc<GateIdentity>,
}

pub struct BrowserHeaders<'a> {
    pub host: Option<&'a [u8]>,
    pub origin: Option<&'a [u8]>,
    pub browser: Option<&'a [u8]>,
    pub owner: Option<&'a [u8]>,
}

/// Same constant-time comparison for the existing trusted owner/browser
/// credentials. Candidate lengths and format are public, not secret content.
fn same_ascii(expected: &[u8], presented: Option<&[u8]>) -> bool {
    let Some(value) = presented else {
        return false;
    };
    !expected.is_empty()
        && expected.is_ascii()
        && value.is_ascii()
        && bool::from(expected.ct_eq(value))
}
impl LocalGate {
    pub fn new(port: u16) -> Result<Self> {
        if port == 0 {
            return Err(SessionError::InvalidGate);
        }
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        Ok(Self(Arc::new(GateIdentity { port, host, origin })))
    }
    pub fn port(&self) -> u16 {
        self.0.port
    }
    pub fn trusted_host(&self, host: Option<&[u8]>) -> bool {
        host == Some(self.0.host.as_bytes())
    }
    pub fn desktop(
        &self,
        exact_target: &str,
        host: Option<&[u8]>,
        origin: Option<&[u8]>,
    ) -> Option<DesktopPermit> {
        (exact_target == DESKTOP_PATH && self.trusted_host(host) && origin.is_none()).then(|| {
            DesktopPermit {
                gate: Arc::clone(&self.0),
            }
        })
    }
    pub fn owner(
        &self,
        parsed_path: &str,
        headers: &BrowserHeaders<'_>,
        expected_browser: &[u8],
        expected_owner: &[u8],
    ) -> Option<OwnerPermit> {
        // Both existing browser and owner credentials are required. The
        // caller must supply its real already established expected tokens.
        (parsed_path == OWNER_PATH
            && self.trusted_host(headers.host)
            && headers.origin == Some(self.0.origin.as_bytes())
            && same_ascii(expected_browser, headers.browser)
            && same_ascii(expected_owner, headers.owner))
        .then(|| OwnerPermit {
            gate: Arc::clone(&self.0),
        })
    }
    pub fn browser_body_limit(&self, exact_target: &str) -> usize {
        if exact_target == OWNER_PATH {
            LARGE_BODY
        } else {
            SMALL_BODY
        }
    }
}

// Tokens are private fixed-size random bytes, never Debug or serialized in
// state. They are encoded to hex only at an explicit existing response/file
// boundary. Best-effort clearing of owned buffers avoids accidental reuse.
fn wipe(bytes: &mut [u8]) {
    for value in bytes {
        // SAFETY: every value is a valid, exclusive mutable byte reference.
        unsafe { std::ptr::write_volatile(value, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}
struct Secret<const N: usize>([u8; N]);
impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}
impl<const N: usize> Secret<N> {
    fn generate(entropy: &mut dyn Entropy) -> Result<Self> {
        let mut secret = Self([0; N]);
        entropy.fill(&mut secret.0)?;
        Ok(secret)
    }
    fn matches(&self, presented: &[u8]) -> bool {
        if presented.len() != 2 * N {
            return false;
        }
        let mut decoded = [0; N];
        fn nibble(b: u8) -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            }
        }
        for (pair, dest) in presented.as_chunks::<2>().0.iter().zip(&mut decoded) {
            let (Some(a), Some(b)) = (nibble(pair[0]), nibble(pair[1])) else {
                return false;
            };
            *dest = (a << 4) | b;
        }
        let matched = bool::from(self.0.ct_eq(&decoded));
        wipe(&mut decoded);
        matched
    }
    fn expose(&self) -> IssuedToken {
        const HEX: &[u8] = b"0123456789abcdef";
        let mut result = String::with_capacity(N * 2);
        for byte in &self.0 {
            result.push(HEX[(byte >> 4) as usize] as char);
            result.push(HEX[(byte & 15) as usize] as char);
        }
        IssuedToken(result)
    }
}
/// Caller uses this only for the existing owner code or desktop session reply.
/// No Clone, Debug, Display, serialization or implicit conversion.
pub struct IssuedToken(String);
impl IssuedToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl Drop for IssuedToken {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8; length/capacity stay unchanged.
        wipe(unsafe { self.0.as_bytes_mut() });
    }
}

trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}
struct Monotonic;
impl Clock for Monotonic {
    fn now(&self) -> Instant {
        Instant::now()
    }
}
trait Entropy: Send {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<()>;
}
struct OsEntropy;
impl Entropy for OsEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<()> {
        getrandom::getrandom(bytes).map_err(|_| SessionError::Entropy)
    }
}
struct Pairing {
    code: Secret<12>,
    expires: Instant,
}
struct Session {
    token: Secret<32>,
    scope: Scope,
}
struct State {
    entropy: Box<dyn Entropy>,
    pairing: Option<Pairing>,
    session: Option<Session>,
    local_lyra: Option<Secret<32>>,
    published: bool,
    closed: bool,
}
impl State {
    fn clear_paired(&mut self) {
        self.pairing = None;
        self.session = None;
    }
    fn scope(&self, presented: &[u8]) -> Option<Scope> {
        if self.closed {
            return None;
        }
        // Existing local Lyra key has precedence, independent of paired scope.
        if self
            .local_lyra
            .as_ref()
            .is_some_and(|k| k.matches(presented))
        {
            return Some(Scope::Lyra);
        }
        self.session
            .as_ref()
            .filter(|s| s.token.matches(presented))
            .map(|s| s.scope)
    }
}

pub struct DesktopAuthority {
    gate: LocalGate,
    mode: AuthorityMode,
    state: Mutex<State>,
    clock: Box<dyn Clock>,
}
impl DesktopAuthority {
    pub fn new(gate: &LocalGate, mode: AuthorityMode) -> Result<Self> {
        Self::with_parts(gate, mode, Box::new(Monotonic), Box::new(OsEntropy))
    }
    fn with_parts(
        gate: &LocalGate,
        mode: AuthorityMode,
        clock: Box<dyn Clock>,
        mut entropy: Box<dyn Entropy>,
    ) -> Result<Self> {
        let local_lyra = if mode == AuthorityMode::FullOwner {
            Some(Secret::generate(&mut *entropy)?)
        } else {
            None
        };
        Ok(Self {
            gate: gate.clone(),
            mode,
            clock,
            state: Mutex::new(State {
                entropy,
                pairing: None,
                session: None,
                local_lyra,
                published: false,
                closed: false,
            }),
        })
    }
    fn owner_matches(&self, permit: &OwnerPermit) -> bool {
        Arc::ptr_eq(&self.gate.0, &permit.gate)
    }
    fn desktop_matches(&self, permit: &DesktopPermit) -> bool {
        Arc::ptr_eq(&self.gate.0, &permit.gate)
    }
    /// An owner rotates pairing and revokes the paired session immediately.
    /// The independent local Lyra capability remains unchanged.
    pub fn issue(&self, permit: OwnerPermit) -> Result<IssuedToken> {
        if !self.owner_matches(&permit) {
            return Err(SessionError::Denied);
        }
        let mut state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Err(SessionError::Closed);
        }
        state.clear_paired();
        let code = Secret::<12>::generate(&mut *state.entropy)?;
        let issued = code.expose();
        let expires = self
            .clock
            .now()
            .checked_add(PAIRING_AGE)
            .ok_or(SessionError::Entropy)?;
        state.pairing = Some(Pairing { code, expires });
        Ok(issued)
    }
    /// Same owner revoke: paired sessions and pending codes only. No local
    /// capability deletion, no operation/approval side effect.
    pub fn revoke(&self, permit: OwnerPermit) -> Result<()> {
        if !self.owner_matches(&permit) {
            return Err(SessionError::Denied);
        }
        let mut state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Err(SessionError::Closed);
        }
        state.clear_paired();
        Ok(())
    }
    /// Only the exact existing `pair`/`pair-lyra` operation shape is accepted.
    /// The caller validates the body shape; this typed scope has no fallback.
    /// An invalid or expired code gives None (403); a valid code is consumed
    /// before session generation, including a failed entropy operation.
    pub fn pair(
        &self,
        permit: &DesktopPermit,
        presented: &[u8],
        scope: Scope,
    ) -> Result<Option<IssuedToken>> {
        if !self.desktop_matches(permit)
            || (self.mode == AuthorityMode::ShellFixture && scope == Scope::Lyra)
        {
            return Ok(None);
        }
        let mut state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Ok(None);
        }
        let now = self.clock.now();
        if !state
            .pairing
            .as_ref()
            .is_some_and(|p| now < p.expires && p.code.matches(presented))
        {
            return Ok(None);
        }
        state.pairing = None;
        let token = Secret::<32>::generate(&mut *state.entropy)?;
        // A collision with the independent local key must not turn a shell
        // session into Lyra. This is a fail-closed entropy fault, not a retry.
        if state
            .local_lyra
            .as_ref()
            .is_some_and(|local| bool::from(local.0.ct_eq(&token.0)))
        {
            return Err(SessionError::SecretCollision);
        }
        let issued = token.expose();
        state.session = Some(Session { token, scope });
        Ok(Some(issued))
    }
    #[cfg(test)]
    pub(crate) fn expire_pairing_for_test(&self) {
        if let Some(pairing) = self.state.lock().expect("test authority").pairing.as_mut() {
            pairing.expires = self.clock.now();
        }
    }
    pub fn paired(&self) -> Result<bool> {
        let state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        Ok(!state.closed && state.session.is_some())
    }
    /// Current scope at admission, not a durable authorization for later
    /// work. In particular body-length classification must be rechecked at
    /// the actual operation after reading the body.
    pub fn current_scope(&self, permit: &DesktopPermit, presented: &[u8]) -> Result<Option<Scope>> {
        if !self.desktop_matches(permit) {
            return Ok(None);
        }
        let state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        Ok(state.scope(presented))
    }
    pub fn body_limit(&self, permit: &DesktopPermit, presented: &[u8]) -> Result<usize> {
        if !self.desktop_matches(permit) {
            return Err(SessionError::Denied);
        }
        Ok(
            if self.current_scope(permit, presented)? == Some(Scope::Lyra) {
                LARGE_BODY
            } else {
                SMALL_BODY
            },
        )
    }
    /// Hold current authorization across only the short existing approval
    /// claim / state decision. Never hold this lock over SDK/tool execution,
    /// HTTP I/O or a callback that calls back into this authority. None means
    /// unauthenticated, not the other scope. The caller validates operations
    /// for the scope; this module never turns a shell grant into a Lyra grant.
    pub fn with_authenticated<T>(
        &self,
        permit: &DesktopPermit,
        presented: &[u8],
        operation: impl FnOnce(Scope) -> T,
    ) -> Result<Option<T>> {
        if !self.desktop_matches(permit) {
            return Ok(None);
        }
        let state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        Ok(state.scope(presented).map(operation))
    }
    /// An already authenticated scope can be narrowed without exposing the
    /// secret. Particularly useful for existing shell-only fixture claims.
    pub fn with_exact_scope<T>(
        &self,
        permit: &DesktopPermit,
        presented: &[u8],
        required: Scope,
        operation: impl FnOnce() -> T,
    ) -> Result<Option<T>> {
        Ok(self
            .with_authenticated(permit, presented, |scope| {
                (scope == required).then(operation)
            })?
            .flatten())
    }
    /// Only the trusted startup path calls this. The ordinary local plugin's
    /// existing private capability file is the sole durable token boundary;
    /// no caller path, guest mount, renderer or generic state writer here.
    pub fn local_publication(&self, platform: Platform) -> Result<Option<LocalPublication>> {
        if platform != Platform::Darwin
            || self.gate.port() != LOCAL_PORT
            || self.mode != AuthorityMode::FullOwner
        {
            return Ok(None);
        }
        let state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Ok(None);
        }
        let Some(key) = state.local_lyra.as_ref() else {
            return Ok(None);
        };
        let token = key.expose();
        let bytes = format!(
            "{{\n  \"key\": \"{}\",\n  \"port\": {LOCAL_PORT}\n}}",
            token.as_str()
        )
        .into_bytes();
        Ok(Some(LocalPublication {
            gate: Arc::clone(&self.gate.0),
            bytes,
        }))
    }
    /// The existing private fixed-path publisher has successfully committed
    /// this exact receipt; a later shutdown can conditionally remove only it.
    pub fn mark_published(&self, publication: &LocalPublication) -> Result<()> {
        if !Arc::ptr_eq(&self.gate.0, &publication.gate) {
            return Err(SessionError::Denied);
        }
        let mut state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Err(SessionError::Closed);
        }
        if !state
            .local_lyra
            .as_ref()
            .is_some_and(|key| matches_capability(publication.as_bytes(), key))
        {
            return Err(SessionError::Denied);
        }
        state.published = true;
        Ok(())
    }
    /// Trusted owner lifecycle only. Atomically invalidate all in-process
    /// credentials. If the private capability was published, return a
    /// conditional removal receipt with no access to the secret itself.
    /// Caller reads the current fixed file with pinned private descriptors,
    /// invokes matches_current, then uses the existing exact-byte CAS revoke.
    pub fn shutdown(&self) -> Result<Option<LocalRevocation>> {
        let mut state = self.state.lock().map_err(|_| SessionError::Poisoned)?;
        if state.closed {
            return Ok(None);
        }
        state.closed = true;
        state.clear_paired();
        let local = state.local_lyra.take();
        Ok(if state.published {
            local.map(|key| LocalRevocation { key })
        } else {
            None
        })
    }
}

pub struct LocalPublication {
    gate: Arc<GateIdentity>,
    bytes: Vec<u8>,
}
impl LocalPublication {
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}
impl Drop for LocalPublication {
    fn drop(&mut self) {
        wipe(&mut self.bytes);
    }
}
pub struct LocalRevocation {
    key: Secret<32>,
}
impl LocalRevocation {
    pub fn matches_current(&self, raw: &[u8]) -> bool {
        matches_capability(raw, &self.key)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityFile {
    key: String,
    port: u16,
}
fn matches_capability(raw: &[u8], key: &Secret<32>) -> bool {
    if raw.len() > 256 {
        return false;
    }
    let Ok(mut file) = serde_json::from_slice::<CapabilityFile>(raw) else {
        return false;
    };
    let matches = file.port == LOCAL_PORT && key.matches(file.key.as_bytes());
    // SAFETY: zero bytes preserve the String's UTF-8 invariant.
    wipe(unsafe { file.key.as_bytes_mut() });
    matches
}

#[cfg(unix)]
#[path = "desktop_authority/console_input.rs"]
pub(crate) mod console_input;

#[cfg(unix)]
#[path = "desktop_authority/folder_picker.rs"]
pub(crate) mod folder_picker;

#[cfg(test)]
#[path = "desktop_authority_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "desktop_authority/shell_decision/mod.rs"]
pub(crate) mod shell_decision;

#[cfg(all(test, unix))]
#[path = "desktop_authority/recorded_task.rs"]
pub(crate) mod recorded_task;
