//! Persistent-stream wrapper for the owner transport's sequencing nonce.
//! The sequence is ordering data only and never authorizes a request.
use super::{
    request_id, QueuedNotExecuted, ReceiptWire, Request, Spec, SubmitError, MAX_ATTEMPTS,
    MAX_FRAME, MAX_RECEIPT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::{Read, Write},
};

#[derive(Serialize)]
struct SequencedRequest<'a> {
    sequence: Option<&'a str>,
    request: Request<'a>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SequencedReceipt {
    sequence: String,
    receipt: ReceiptWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultEnvelope {
    sequence: String,
    receipt: Report,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    execution_supported: bool,
    request_id: String,
    status: String,
    outcome: Option<String>,
    owner_text: Option<String>,
}

const OWNER_TEXT_LIMIT: usize = 4096;
const OWNER_REPLY_FRAME: usize = 9216;
fn valid_owner_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= OWNER_TEXT_LIMIT
        && s.chars()
            .all(|c| matches!(c, ' '..='~' | 'А'..='я' | 'ё' | 'Ё' | '\n' | '\t'))
}

/// One caller-supplied pinned stream, one in-flight request. No reconnect,
/// retry or stream replacement API. The caller must enforce all transport
/// deadlines. A malformed, missing, stale or partial response retires the
/// stream permanently. The fresh nonce chains frame ordering, not identity.
pub struct SequencedSession<S> {
    stream: Option<S>,
    attempted: BTreeSet<String>,
    sequences: BTreeSet<String>,
    next: Option<String>,
}
impl<S: Read + Write> SequencedSession<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream: Some(stream),
            attempted: BTreeSet::new(),
            sequences: BTreeSet::new(),
            next: None,
        }
    }
    pub fn is_retired(&self) -> bool {
        self.stream.is_none()
    }
    // Only IDs queued through this still-open helper may be queried.
    pub(super) fn result(&mut self, id: &str) -> Result<Value, SubmitError> {
        if self.is_retired() {
            return Err(SubmitError::StreamRetired);
        }
        if !self.attempted.contains(id) {
            return Err(SubmitError::InvalidRequest);
        }
        if self.sequences.len() >= MAX_ATTEMPTS * 9 {
            return Err(SubmitError::LimitReached);
        }
        let body = serde_json::to_vec(
            &json!({"sequence":self.next,"request":{"version":1,"op":"result","request_id":id}}),
        )
        .map_err(|_| SubmitError::InvalidRequest)?;
        let result = (|| {
            let raw = exchange_raw(self.stream.as_mut().expect("checked stream"), &body, OWNER_REPLY_FRAME)?;
            let response: ResultEnvelope =
                serde_json::from_slice(&raw).map_err(|_| SubmitError::OutcomeUnknown)?;
            let r = response.receipt;
            if r.execution_supported
                || r.request_id != id
                || !request_id(&response.sequence)
                || !self.sequences.insert(response.sequence.clone())
            {
                return Err(SubmitError::OutcomeUnknown);
            }
            let mut receipt =
                json!({"execution_supported":false,"request_id":id,"status":r.status});
            match (r.status.as_str(), r.outcome.as_deref()) {
                ("awaiting-owner" | "unavailable", None) => {}
                ("owner-result", Some(o @ ("succeeded" | "failed" | "declined" | "cancelled"))) => {
                    receipt["outcome"] = json!(o);
                    if let Some(text) = r.owner_text {
                        if !valid_owner_text(&text) {
                            return Err(SubmitError::OutcomeUnknown);
                        }
                        receipt["owner_text"] = json!(text);
                    }
                }
                _ => return Err(SubmitError::OutcomeUnknown),
            }
            let wire: Value =
                serde_json::from_slice(&raw).map_err(|_| SubmitError::OutcomeUnknown)?;
            if wire != json!({"sequence":response.sequence,"receipt":receipt}) {
                return Err(SubmitError::OutcomeUnknown);
            }
            self.next = Some(response.sequence);
            Ok(receipt)
        })();
        if result.is_err() {
            self.stream.take();
        }
        result
    }
    pub fn submit(&mut self, id: &str, spec: Spec) -> Result<QueuedNotExecuted, SubmitError> {
        if self.is_retired() {
            return Err(SubmitError::StreamRetired);
        }
        if !request_id(id) {
            return Err(SubmitError::InvalidRequest);
        }
        let body = serde_json::to_vec(&SequencedRequest {
            sequence: self.next.as_deref(),
            request: Request {
                version: 1,
                op: "submit",
                request_id: id,
                spec: &spec,
            },
        })
        .map_err(|_| SubmitError::InvalidRequest)?;
        if body.is_empty() || body.len() > MAX_FRAME {
            return Err(SubmitError::InvalidRequest);
        }
        if self.attempted.contains(id) {
            self.stream.take();
            return Err(SubmitError::DuplicateRequest);
        }
        if self.attempted.len() >= MAX_ATTEMPTS || self.sequences.len() >= MAX_ATTEMPTS * 9 {
            self.stream.take();
            return Err(SubmitError::LimitReached);
        }
        self.attempted.insert(id.to_owned());
        let result = exchange(self.stream.as_mut().expect("checked stream"), &body, id);
        match result {
            Ok(response) if self.sequences.insert(response.sequence.clone()) => {
                self.next = Some(response.sequence);
                Ok(QueuedNotExecuted {
                    request_id: response.receipt.request_id,
                })
            }
            // Never make another call on a potentially desynchronized stream.
            _ => {
                self.stream.take();
                Err(SubmitError::OutcomeUnknown)
            }
        }
    }
}
fn exchange_raw(stream: &mut (impl Read + Write), body: &[u8], limit: usize) -> Result<Vec<u8>, SubmitError> {
    stream
        .write_all(&(body.len() as u32).to_be_bytes())
        .map_err(|_| SubmitError::OutcomeUnknown)?;
    stream
        .write_all(body)
        .map_err(|_| SubmitError::OutcomeUnknown)?;
    stream.flush().map_err(|_| SubmitError::OutcomeUnknown)?;
    let mut prefix = [0; 4];
    stream
        .read_exact(&mut prefix)
        .map_err(|_| SubmitError::OutcomeUnknown)?;
    let n = u32::from_be_bytes(prefix) as usize;
    if n == 0 || n > limit {
        return Err(SubmitError::OutcomeUnknown);
    }
    let mut raw = vec![0; n];
    stream
        .read_exact(&mut raw)
        .map_err(|_| SubmitError::OutcomeUnknown)?;
    Ok(raw)
}
fn exchange(
    stream: &mut (impl Read + Write),
    body: &[u8],
    id: &str,
) -> Result<SequencedReceipt, SubmitError> {
    let raw = exchange_raw(stream, body, MAX_RECEIPT)?;
    // Require both wrapper and receipt to be JSON objects, not positional
    // sequences (accepted by Serde struct visitors). Then deserialize again
    // using strict structs, which reject duplicates as well as unknown fields.
    let shape: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| SubmitError::OutcomeUnknown)?;
    if !shape.is_object()
        || !shape
            .get("receipt")
            .is_some_and(serde_json::Value::is_object)
    {
        return Err(SubmitError::OutcomeUnknown);
    }
    let response: SequencedReceipt =
        serde_json::from_slice(&raw).map_err(|_| SubmitError::OutcomeUnknown)?;
    if !request_id(&response.sequence)
        || response.receipt.status != "queued-not-executed"
        || response.receipt.request_id != id
        || response.receipt.execution_supported
    {
        return Err(SubmitError::OutcomeUnknown);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::{os::unix::net::UnixStream, thread, time::Duration};
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const ID2: &str = "1123456789abcdef0123456789abcdef";
    const ID3: &str = "2123456789abcdef0123456789abcdef";
    const NONCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NONCE2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fn spec() -> Spec {
        Spec::new(
            "/bin/cat".into(),
            vec!["input0".into()],
            vec!["x.txt".into()],
        )
        .unwrap()
    }
    fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        }
        (a, b)
    }
    fn packet(raw: &[u8]) -> Vec<u8> {
        let mut out = (raw.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(raw);
        out
    }
    fn receipt(id: &str, nonce: &str) -> Vec<u8> {
        packet(&serde_json::to_vec(&json!({"sequence":nonce,"receipt":{"status":"queued-not-executed","request_id":id,"execution_supported":false}})).unwrap())
    }
    fn receive(stream: &mut UnixStream) -> Value {
        let mut p = [0; 4];
        stream.read_exact(&mut p).unwrap();
        let n = u32::from_be_bytes(p) as usize;
        assert!(n > 0 && n <= MAX_FRAME);
        let mut b = vec![0; n];
        stream.read_exact(&mut b).unwrap();
        serde_json::from_slice(&b).unwrap()
    }
    fn expected(id: &str, sequence: Value) -> Value {
        json!({"sequence":sequence,"request":{"version":1,"op":"submit","request_id":id,"spec":{"program":"/bin/cat","args":["input0"],"inputs":["x.txt"]}}})
    }
    fn eof(stream: &mut UnixStream) {
        let mut b = [0; 1];
        assert_eq!(stream.read(&mut b).unwrap(), 0);
    }
    #[test]
    fn exact_wrapper_two_sequential_frames_nonce_not_authority() {
        let (mut host, guest) = pair();
        let t = thread::spawn(move || {
            assert_eq!(receive(&mut host), expected(ID, Value::Null));
            for frag in receipt(ID, NONCE).chunks(2) {
                host.write_all(frag).unwrap();
            }
            assert_eq!(receive(&mut host), expected(ID2, json!(NONCE)));
            host.write_all(&receipt(ID2, NONCE2)).unwrap();
            eof(&mut host);
        });
        let mut s = SequencedSession::new(guest);
        assert_eq!(s.submit(ID, spec()).unwrap().request_id(), ID);
        assert_eq!(s.submit(ID2, spec()).unwrap().request_id(), ID2);
        assert!(!s.is_retired());
        // Accidental duplicate is never written, and the stream is retired.
        assert_eq!(s.submit(ID, spec()), Err(SubmitError::DuplicateRequest));
        assert!(s.is_retired());
        assert_eq!(s.submit(ID3, spec()), Err(SubmitError::StreamRetired));
        t.join().unwrap();
    }
    #[test]
    fn stale_repeated_sequence_retires_stream_even_with_matching_receipt() {
        let (mut host, guest) = pair();
        let t = thread::spawn(move || {
            assert_eq!(receive(&mut host), expected(ID, Value::Null));
            host.write_all(&receipt(ID, NONCE)).unwrap();
            assert_eq!(receive(&mut host), expected(ID2, json!(NONCE)));
            host.write_all(&receipt(ID2, NONCE)).unwrap();
            eof(&mut host);
        });
        let mut s = SequencedSession::new(guest);
        assert!(s.submit(ID, spec()).is_ok());
        assert_eq!(s.submit(ID2, spec()), Err(SubmitError::OutcomeUnknown));
        assert!(s.is_retired());
        assert_eq!(s.submit(ID2, spec()), Err(SubmitError::StreamRetired));
        assert_eq!(s.submit(ID3, spec()), Err(SubmitError::StreamRetired));
        t.join().unwrap();
    }
    #[test]
    fn partial_write_retires_and_drops_stream() {
        use std::{cell::Cell, io, rc::Rc};
        struct BadWriter {
            calls: Rc<Cell<usize>>,
            dropped: Rc<Cell<bool>>,
        }
        impl Read for BadWriter {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("read after broken write")
            }
        }
        impl Write for BadWriter {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                let n = self.calls.get();
                self.calls.set(n + 1);
                if n == 0 {
                    Ok(b.len().min(2))
                } else {
                    Err(io::ErrorKind::BrokenPipe.into())
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                panic!("flush after broken write")
            }
        }
        impl Drop for BadWriter {
            fn drop(&mut self) {
                self.dropped.set(true);
            }
        }
        let calls = Rc::new(Cell::new(0));
        let dropped = Rc::new(Cell::new(false));
        let mut s = SequencedSession::new(BadWriter {
            calls: calls.clone(),
            dropped: dropped.clone(),
        });
        assert_eq!(s.submit(ID, spec()), Err(SubmitError::OutcomeUnknown));
        assert!(s.is_retired() && dropped.get());
        assert_eq!(calls.get(), 2);
        assert_eq!(s.submit(ID2, spec()), Err(SubmitError::StreamRetired));
        assert_eq!(calls.get(), 2);
    }
    #[test]
    fn malformed_partial_unknown_wrapper_retires_without_retry() {
        let valid = format!(
            r#"{{"sequence":"{NONCE}","receipt":{{"status":"queued-not-executed","request_id":"{ID}","execution_supported":false}}}}"#
        );
        let mut partial = receipt(ID, NONCE);
        partial.pop();
        for reply in [
            vec![],
            vec![0; 4],
            partial,
            ((MAX_RECEIPT + 1) as u32).to_be_bytes().to_vec(),
            receipt(ID2, NONCE),
            receipt(ID, "not-hex"),
            packet(valid.replace("false", "true").as_bytes()),
            packet(
                valid
                    .replace("false}}", "false},\"project\":\"secret\"}")
                    .as_bytes(),
            ),
            packet(
                valid
                    .replace("false}}", &format!("false}},\"sequence\":\"{NONCE}\"}}"))
                    .as_bytes(),
            ),
            packet(
                valid
                    .replace("false}}", "false,\"execution_supported\":false}}")
                    .as_bytes(),
            ),
            packet(
                format!(
                    r#"{{"sequence":"{NONCE}","receipt":["queued-not-executed","{ID}",false]}}"#
                )
                .as_bytes(),
            ),
        ] {
            let (mut host, guest) = pair();
            let peer = thread::spawn(move || {
                assert_eq!(receive(&mut host), expected(ID, Value::Null));
                let _ = host.write_all(&reply);
                host.shutdown(std::net::Shutdown::Write).ok();
                eof(&mut host);
            });
            let mut s = SequencedSession::new(guest);
            assert_eq!(s.submit(ID, spec()), Err(SubmitError::OutcomeUnknown));
            assert!(s.is_retired());
            assert_eq!(s.submit(ID, spec()), Err(SubmitError::StreamRetired));
            assert_eq!(s.submit(ID2, spec()), Err(SubmitError::StreamRetired));
            peer.join().unwrap();
        }
    }
}
