//! Submit-only client for a future VM-bound Host Shell proposal channel.
//! The caller must supply a one-shot, already admitted transport with strict
//! read/write deadlines. Nothing opens devices, chooses paths, grants access,
//! executes programs, obtains output or identifies a VM/project/chat here.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};

const MAX_FRAME: usize = 32_000;
const MAX_RECEIPT: usize = 512;
const MAX_ATTEMPTS: usize = 16;

mod sequence;
pub use sequence::SequencedSession;
pub mod client;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    InvalidRequest,
    DuplicateRequest,
    LimitReached,
    /// No bytes sent: a previous ambiguous or replayed exchange retired the stream.
    StreamRetired,
    /// A frame may have arrived: do not resend, even on a new connection.
    OutcomeUnknown,
}

/// Validated text only. Paths remain relative names, not file reads or grants.
#[derive(Debug, Serialize)]
struct Step {
    program: String,
    args: Vec<String>,
    inputs: Vec<String>,
}
fn ascii(s: &str, limit: usize) -> bool {
    s.len() <= limit && s.bytes().all(|b| (32..=126).contains(&b))
}
fn leaf(s: &str, spaces: bool) -> bool {
    s.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-. ".contains(&b) && (spaces || b != b' '))
}
fn program(s: &str) -> bool {
    // A bare program name is only a request to resolve the owner's PATH.
    // No implicit executable grant or execution follows from this selector.
    let p = s
        .strip_prefix("/bin/")
        .or_else(|| s.strip_prefix("/usr/bin/"))
        .unwrap_or(s);
    p.len() <= 128 && leaf(p, false)
}
fn file(s: &str) -> bool {
    s.len() <= 500 && s.split('/').count() <= 12 && s.split('/').all(|p| leaf(p, true))
}
fn request_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn input(s: &str, index: usize) -> bool {
    if let Some(raw) = s.strip_prefix("step:") {
        return raw
            .parse::<usize>()
            .is_ok_and(|n| n > 0 && n <= index && n.to_string() == raw);
    }
    file(s)
}
impl Step {
    fn valid(&self, index: usize) -> bool {
        program(&self.program)
            && self.args.len() <= 64
            && self.args.iter().all(|x| ascii(x, 2048))
            && self.args.iter().map(|x| x.len()).sum::<usize>() <= 12_000
            && self.inputs.len() <= 12
            && self.inputs.iter().all(|x| input(x, index))
            && self.inputs.iter().collect::<BTreeSet<_>>().len() == self.inputs.len()
    }
}
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum SpecData {
    Single(Step),
    Sequence { steps: Vec<Step> },
}
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct Spec(SpecData);
impl Spec {
    pub fn new(
        program: String,
        args: Vec<String>,
        inputs: Vec<String>,
    ) -> Result<Self, SubmitError> {
        let s = Step {
            program,
            args,
            inputs,
        };
        s.valid(0)
            .then_some(Self(SpecData::Single(s)))
            .ok_or(SubmitError::InvalidRequest)
    }
    fn sequence(steps: Vec<Step>) -> Result<Self, SubmitError> {
        ((2..=6).contains(&steps.len()) && steps.iter().enumerate().all(|(i, s)| s.valid(i)))
            .then_some(Self(SpecData::Sequence { steps }))
            .ok_or(SubmitError::InvalidRequest)
    }
}
#[derive(Serialize)]
struct Request<'a> {
    version: u8,
    op: &'static str,
    request_id: &'a str,
    spec: &'a Spec,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptWire {
    status: String,
    request_id: String,
    execution_supported: bool,
}
/// A confirmed queue receipt is deliberately not an approval, result or run ID.
#[derive(Debug, PartialEq, Eq)]
pub struct QueuedNotExecuted {
    request_id: String,
}
impl QueuedNotExecuted {
    pub fn request_id(&self) -> &str {
        &self.request_id
    }
}

/// The local duplicate guard lives for one admitted endpoint lifetime. Keep
/// this instance across new one-shot connections. IDs are caller-selected
/// opaque unique 32-character lowercase hex, not credentials. The host still
/// owns deduplication: fresh processes/sessions cannot establish authority or
/// make an ambiguous prior submission safe to retry.
#[derive(Default)]
pub struct Session {
    attempted: BTreeSet<String>,
}
impl Session {
    /// Consume one stream and make exactly one bounded exchange. Treat every
    /// error from the first write onward (including partial writes, missing,
    /// malformed, stale, oversized or trailing receipt bytes) as uncertain.
    /// Require peer EOF after the one receipt frame; the future transport must
    /// close its response half and the caller must configure deadlines. Never
    /// supply an unbounded blocking device here or reuse the stream.
    pub fn submit(
        &mut self,
        mut stream: impl Read + Write,
        id: &str,
        spec: Spec,
    ) -> Result<QueuedNotExecuted, SubmitError> {
        if !request_id(id) {
            return Err(SubmitError::InvalidRequest);
        }
        let body = serde_json::to_vec(&Request {
            version: 1,
            op: "submit",
            request_id: id,
            spec: &spec,
        })
        .map_err(|_| SubmitError::InvalidRequest)?;
        if body.is_empty() || body.len() > MAX_FRAME {
            return Err(SubmitError::InvalidRequest);
        }
        if self.attempted.contains(id) {
            return Err(SubmitError::DuplicateRequest);
        }
        if self.attempted.len() >= MAX_ATTEMPTS {
            return Err(SubmitError::LimitReached);
        }
        self.attempted.insert(id.to_owned());
        // Record before touching the supplied transport: no automatic retry.
        stream
            .write_all(&(body.len() as u32).to_be_bytes())
            .map_err(|_| SubmitError::OutcomeUnknown)?;
        stream
            .write_all(&body)
            .map_err(|_| SubmitError::OutcomeUnknown)?;
        stream.flush().map_err(|_| SubmitError::OutcomeUnknown)?;
        let mut prefix = [0; 4];
        stream
            .read_exact(&mut prefix)
            .map_err(|_| SubmitError::OutcomeUnknown)?;
        let n = u32::from_be_bytes(prefix) as usize;
        if n == 0 || n > MAX_RECEIPT {
            return Err(SubmitError::OutcomeUnknown);
        }
        let mut raw = vec![0; n];
        stream
            .read_exact(&mut raw)
            .map_err(|_| SubmitError::OutcomeUnknown)?;
        // Serde structs also support sequences; require a JSON object.
        if raw
            .iter()
            .copied()
            .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            != Some(b'{')
        {
            return Err(SubmitError::OutcomeUnknown);
        }
        let receipt: ReceiptWire =
            serde_json::from_slice(&raw).map_err(|_| SubmitError::OutcomeUnknown)?;
        if receipt.status != "queued-not-executed"
            || receipt.request_id != id
            || receipt.execution_supported
        {
            return Err(SubmitError::OutcomeUnknown);
        }
        let mut extra = [0; 1];
        if stream
            .read(&mut extra)
            .map_err(|_| SubmitError::OutcomeUnknown)?
            != 0
        {
            return Err(SubmitError::OutcomeUnknown);
        }
        Ok(QueuedNotExecuted {
            request_id: receipt.request_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::{
        io::{self, Cursor},
        os::unix::net::UnixStream,
        thread,
        time::Duration,
    };

    const ID: &str = "0123456789abcdef0123456789abcdef";
    fn example() -> Spec {
        Spec::new(
            "/bin/cat".into(),
            vec!["input0".into(), "quote\" slash\\".into()],
            vec!["sub/Data 1.txt".into()],
        )
        .unwrap()
    }
    fn packet(raw: &[u8]) -> Vec<u8> {
        let mut out = (raw.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(raw);
        out
    }
    fn receipt(id: &str) -> Vec<u8> {
        packet(format!(r#"{{"status":"queued-not-executed","request_id":"{id}","execution_supported":false}}"#).as_bytes())
    }
    fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        }
        (a, b)
    }
    fn read_request(host: &mut UnixStream) -> Value {
        let mut prefix = [0; 4];
        host.read_exact(&mut prefix).unwrap();
        let n = u32::from_be_bytes(prefix) as usize;
        assert!(n > 0 && n <= MAX_FRAME);
        let mut body = vec![0; n];
        host.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }
    fn host_receive(mut host: UnixStream, reply: Vec<u8>) -> Vec<Value> {
        let request = read_request(&mut host);
        // Fragment the header/body to prove the client handles partial reads.
        for chunk in reply.chunks(3) {
            if host.write_all(chunk).is_err() {
                break;
            }
        }
        // Closing the write half proves there is precisely one receipt.
        host.shutdown(std::net::Shutdown::Write).ok();
        let mut extra = Vec::new();
        host.read_to_end(&mut extra).unwrap();
        assert!(extra.is_empty());
        vec![request]
    }
    struct NoIo;
    impl Read for NoIo {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("unexpected read")
        }
    }
    impl Write for NoIo {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("unexpected write")
        }
        fn flush(&mut self) -> io::Result<()> {
            panic!("unexpected flush")
        }
    }
    #[test]
    fn exact_single_request_and_receipt_no_scope_or_authority() {
        let (host, guest) = pair();
        let peer = thread::spawn(move || host_receive(host, receipt(ID)));
        let mut session = Session::default();
        let r = session.submit(guest, ID, example()).unwrap();
        assert_eq!(r.request_id(), ID);
        assert_eq!(
            peer.join().unwrap(),
            vec![json!({"version":1,"op":"submit","request_id":ID,
          "spec":{"program":"/bin/cat","args":["input0","quote\" slash\\"],"inputs":["sub/Data 1.txt"]}})]
        );
        assert_eq!(
            session.submit(NoIo, ID, example()),
            Err(SubmitError::DuplicateRequest)
        );
    }
    #[test]
    fn malformed_stale_partial_trailing_receipts_are_unknown_and_never_resent() {
        let expected = format!(
            r#"{{"status":"queued-not-executed","request_id":"{ID}","execution_supported":false}}"#
        );
        let mut trailing = receipt(ID);
        trailing.extend_from_slice(&receipt(ID));
        let mut partial = receipt(ID);
        partial.pop();
        let cases = vec![
            Vec::new(),
            vec![0, 0],
            vec![0; 4],
            ((MAX_RECEIPT + 1) as u32).to_be_bytes().to_vec(),
            partial,
            packet(&[0xff]),
            packet(b"[]"),
            receipt(&"a".repeat(32)),
            packet(
                expected
                    .replace("queued-not-executed", "executed")
                    .as_bytes(),
            ),
            packet(expected.replace("false", "true").as_bytes()),
            packet(
                expected
                    .replace("false}", "false,\"owner\":\"secret\"}")
                    .as_bytes(),
            ),
            packet(
                expected
                    .replace("false}", "false,\"execution_supported\":false}")
                    .as_bytes(),
            ),
            packet(
                expected
                    .replace("false}", "false,\"request_id\":\"ignored\"}")
                    .as_bytes(),
            ),
            packet(expected.replace("false}", "false}{} ").as_bytes()),
            trailing,
        ];
        for reply in cases {
            let (host, guest) = pair();
            let peer = thread::spawn(move || host_receive(host, reply));
            let mut session = Session::default();
            assert_eq!(
                session.submit(guest, ID, example()),
                Err(SubmitError::OutcomeUnknown)
            );
            assert_eq!(peer.join().unwrap().len(), 1);
            assert_eq!(
                session.submit(NoIo, ID, example()),
                Err(SubmitError::DuplicateRequest)
            );
        }
    }
    #[test]
    fn invalid_spec_is_rejected_and_max_valid_frame_fits() {
        for name in ["fixture-tool", "node", "cat"] {
            assert!(Spec::new(name.into(), vec![], vec![]).is_ok());
        }
        for program in [
            "",
            ".hidden",
            "../tool",
            "dir/tool",
            "grant:id",
            "tool arg",
            "tool;whoami",
            "/bin/../cat",
            "/bin/",
            "/usr/local/bin/cat",
            "/bin/.hidden",
            "/bin/cat x",
        ] {
            assert!(Spec::new(program.into(), vec![], vec![]).is_err());
        }
        for input in [
            "/private.txt",
            "../file",
            "x//y",
            "x/./y",
            "grant:abc",
            ".hidden",
            "x\ny",
        ] {
            assert!(Spec::new("/bin/cat".into(), vec![], vec![input.into()]).is_err());
        }
        assert!(Spec::new("/bin/cat".into(), vec!["\n".into()], vec![]).is_err());
        assert!(Spec::new("/bin/cat".into(), vec![], vec!["a".into(), "a".into()]).is_err());
        assert!(Spec::new(
            "/bin/cat".into(),
            vec![],
            vec!["a/b/c/d/e/f/g/h/i/j/k/l/m".into()]
        )
        .is_err());
        let mut session = Session::default();
        assert_eq!(
            session.submit(NoIo, "INVALID", example()),
            Err(SubmitError::InvalidRequest)
        );
        // Escaping expands printable quote/backslash arguments. This still
        // passes per-field validation but the encoded frame stays bounded.
        let spec = Spec::new(
            "/bin/cat".into(),
            vec!["\\".repeat(2000); 6],
            (0..12).map(|i| format!("{i}{}", "a".repeat(496))).collect(),
        )
        .unwrap();
        // With the current maxima, even this case fits; exercise validation
        // rather than claiming an impossible oversized valid request.
        let body = serde_json::to_vec(&Request {
            version: 1,
            op: "submit",
            request_id: ID,
            spec: &spec,
        })
        .unwrap();
        assert!(body.len() <= MAX_FRAME);
    }
    struct FailsWrite {
        written: usize,
    }
    impl Read for FailsWrite {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("read after failed write")
        }
    }
    impl Write for FailsWrite {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.written == 0 {
                let n = data.len().min(2);
                self.written += n;
                Ok(n)
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            panic!("flush after failed write")
        }
    }
    struct Memory {
        input: Cursor<Vec<u8>>,
    }
    impl Read for Memory {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.input.read(b)
        }
    }
    impl Write for Memory {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn partial_write_and_attempt_limit_fail_closed() {
        let mut session = Session::default();
        assert_eq!(
            session.submit(FailsWrite { written: 0 }, ID, example()),
            Err(SubmitError::OutcomeUnknown)
        );
        assert_eq!(
            session.submit(NoIo, ID, example()),
            Err(SubmitError::DuplicateRequest)
        );
        for i in 0..15 {
            let id = format!("{i:032x}");
            assert_eq!(
                session
                    .submit(
                        Memory {
                            input: Cursor::new(receipt(&id))
                        },
                        &id,
                        example()
                    )
                    .unwrap()
                    .request_id(),
                id
            );
        }
        assert_eq!(
            session.submit(NoIo, &"f".repeat(32), example()),
            Err(SubmitError::LimitReached)
        );
    }
}
