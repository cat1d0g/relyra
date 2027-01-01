//! Explicit foreground request and owner-status session. A caller keeps this one process
//! and its stdin/stdout pipes open across requests; no local listener, daemon,
//! process launch or automatic retry/reconnect is part of this adapter.
use super::{request_id, SequencedSession, Spec, SubmitError, MAX_FRAME};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, BufRead, Read, Write};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run_fixed_cli;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputStep {
    program: String,
    args: Vec<String>,
    inputs: Vec<String>,
}
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum InputSpec {
    Single(InputStep),
    Sequence { steps: Vec<InputStep> },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRequest {
    version: u8,
    op: String,
    request_id: String,
    spec: InputSpec,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultRequest {
    version: u8,
    op: String,
    request_id: String,
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// One bounded LF-terminated JSON input. No silent skipping, recovery or
/// allocation proportional to unbounded stdin. EOF between lines is normal;
/// EOF in a line is malformed and never admitted to the host.
fn next(input: &mut impl BufRead) -> io::Result<Option<(String, Option<Spec>)>> {
    let mut raw = Vec::new();
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            return if raw.is_empty() {
                Ok(None)
            } else {
                Err(invalid())
            };
        }
        let newline = chunk.iter().position(|&b| b == b'\n');
        let take = newline.unwrap_or(chunk.len());
        if raw.len().saturating_add(take) > MAX_FRAME {
            return Err(invalid());
        }
        raw.extend_from_slice(&chunk[..take]);
        input.consume(take + usize::from(newline.is_some()));
        if newline.is_some() {
            break;
        }
    }
    let shape: serde_json::Value = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    if shape["op"] == "result" {
        let r: ResultRequest = serde_json::from_slice(&raw).map_err(|_| invalid())?;
        if r.version != 1 || r.op != "result" || !request_id(&r.request_id) {
            return Err(invalid());
        }
        return Ok(Some((r.request_id, None)));
    }
    if !shape.is_object()
        || !shape.get("spec").is_some_and(serde_json::Value::is_object)
        || shape["spec"].get("steps").is_some_and(|s| {
            !s.as_array()
                .is_some_and(|a| a.iter().all(serde_json::Value::is_object))
        })
    {
        return Err(invalid());
    }
    // Strict structs reject duplicate fields even though the shape check's
    // generic JSON object representation does not preserve duplicates.
    let r: InputRequest = serde_json::from_slice(&raw).map_err(|_| invalid())?;
    if r.version != 1 || r.op != "submit" || !request_id(&r.request_id) {
        return Err(invalid());
    }
    let spec = match r.spec {
        InputSpec::Single(s) => Spec::new(s.program, s.args, s.inputs),
        InputSpec::Sequence { steps } => Spec::sequence(
            steps
                .into_iter()
                .map(|s| super::Step {
                    program: s.program,
                    args: s.args,
                    inputs: s.inputs,
                })
                .collect(),
        ),
    }
    .map_err(|_| invalid())?;
    Ok(Some((r.request_id, Some(spec))))
}
fn output(w: &mut impl Write, status: &str, id: Option<&str>) -> io::Result<()> {
    let mut value = json!({"status":status,"execution_supported":false});
    if let Some(id) = id {
        value["request_id"] = json!(id);
    }
    serde_json::to_writer(&mut *w, &value)?;
    w.write_all(b"\n")?;
    w.flush()
}
fn read_or_report(
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Option<(String, Option<Spec>)>> {
    match next(input) {
        Ok(r) => Ok(r),
        Err(_) => {
            output(out, "invalid-request", None)?;
            Err(invalid())
        }
    }
}

/// Generic injection boundary for tests. The production factory opens only
/// the validated fixed virtio character device. Open lazily after the first
/// valid input, exactly once. `begin` sets one absolute exchange deadline.
/// Never return sequence values, host metadata, plans or execution output.
fn serve<S: Read + Write, B: FnMut()>(
    input: &mut impl BufRead,
    out: &mut impl Write,
    open: impl FnOnce() -> io::Result<(S, B)>,
) -> io::Result<()> {
    let Some((mut id, mut spec)) = read_or_report(input, out)? else {
        return Ok(());
    };
    if spec.is_none() {
        output(out, "invalid-request", None)?;
        return Err(invalid());
    }
    let (stream, mut begin) = match open() {
        Ok(v) => v,
        Err(_) => {
            output(out, "channel-unavailable", Some(&id))?;
            return Err(io::ErrorKind::NotConnected.into());
        }
    };
    let mut session = SequencedSession::new(stream);
    loop {
        begin();
        let response=match spec{
            Some(s)=>session.submit(&id,s).map(|r|json!({"execution_supported":false,"request_id":r.request_id(),"status":"queued-not-executed"})),
            None=>session.result(&id),
        };
        match response {
            Ok(receipt) => {
                serde_json::to_writer(&mut *out, &receipt).map_err(|_| invalid())?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
            Err(e) => {
                let status = match e {
                    SubmitError::InvalidRequest => "invalid-request",
                    SubmitError::DuplicateRequest => "duplicate-request",
                    SubmitError::LimitReached => "session-exhausted",
                    SubmitError::StreamRetired => "channel-unavailable",
                    SubmitError::OutcomeUnknown => "outcome-unknown",
                };
                output(out, status, Some(&id))?;
                // Ambiguous receipt never triggers another write, new open,
                // reconnect or retry. Drop the persistent stream on any error.
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        match read_or_report(input, out)? {
            Some((next_id, next_spec)) => {
                id = next_id;
                spec = next_spec;
            }
            None => return Ok(()),
        }
    }
}

// Linux udev's fixed virtio-port alias resolves to a direct /dev/vportNpM
// character node. This parser does not resolve or open a path.
#[cfg(any(target_os = "linux", test))]
fn canonical_device_name(path: &std::path::Path) -> Option<&str> {
    let leaf = path.file_name()?.to_str()?;
    if path.to_str()? != format!("/dev/{leaf}") {
        return None;
    }
    let (controller, port) = leaf.strip_prefix("vport")?.split_once('p')?;
    let decimal = |s: &str| {
        !s.is_empty()
            && s.len() <= 10
            && s.bytes().all(|b| b.is_ascii_digit())
            && s.parse::<u32>().is_ok_and(|n| n.to_string() == s)
    };
    if decimal(controller) && decimal(port) {
        Some(leaf)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Cursor, os::unix::net::UnixStream, thread, time::Duration};
    const ID: &str = "0123456789abcdef0123456789abcdef";
    const ID2: &str = "1123456789abcdef0123456789abcdef";
    const S1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const S2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    fn request(id: &str) -> serde_json::Value {
        json!({"version":1,"op":"submit","request_id":id,"spec":{"program":"/bin/cat","args":["input0"],"inputs":["data.txt"]}})
    }
    fn line(id: &str) -> String {
        request(id).to_string() + "\n"
    }
    fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
        }
        (a, b)
    }
    fn receive(s: &mut UnixStream) -> serde_json::Value {
        let mut p = [0; 4];
        s.read_exact(&mut p).unwrap();
        let n = u32::from_be_bytes(p) as usize;
        assert!(n > 0 && n <= MAX_FRAME);
        let mut b = vec![0; n];
        s.read_exact(&mut b).unwrap();
        serde_json::from_slice(&b).unwrap()
    }
    fn receipt(s: &mut UnixStream, id: &str, sequence: &str) {
        let raw=serde_json::to_vec(&json!({"sequence":sequence,"receipt":{"status":"queued-not-executed","request_id":id,"execution_supported":false}})).unwrap();
        s.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
        s.write_all(&raw).unwrap();
    }
    fn eof(s: &mut UnixStream) {
        let mut b = [0];
        assert_eq!(s.read(&mut b).unwrap(), 0);
    }
    fn statuses(raw: Vec<u8>) -> Vec<serde_json::Value> {
        String::from_utf8(raw)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn status(status: &str, id: Option<&str>) -> serde_json::Value {
        let mut v = json!({"status":status,"execution_supported":false});
        if let Some(id) = id {
            v["request_id"] = json!(id);
        }
        v
    }
    #[test]
    fn sequence_input_validates_every_step_before_transport() {
        let id = "a".repeat(32);
        let mut r = request(&id);
        let first = r["spec"].clone();
        let second = json!({"program":"uniq","args":["input0"],"inputs":["step:1"]});
        let spec = json!({"steps":[first,second]});
        r["spec"] = spec.clone();
        let raw = format!("{}\n", r);
        let (_, parsed) = next(&mut raw.as_bytes()).unwrap().unwrap();
        assert_eq!(serde_json::to_value(parsed.unwrap()).unwrap(), spec);
        for bad in [
            json!({"steps":[first]}),
            json!({"steps":[second,first]}),
            json!({"steps":vec![first.clone();7]}),
            json!({"steps":[first,["uniq",[],["step:1"]]]}),
            json!({"program":"cat","args":[],"inputs":[],"steps":[first,second]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:2"]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:01"]}]}),
            json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:1","step:1"]}]}),
            json!({"steps":[first,{"program":"grant:bad","args":[],"inputs":[]}]}),
        ] {
            r["spec"] = bad;
            assert!(next(&mut format!("{}\n", r).as_bytes()).is_err());
        }
        let duplicate = format!(
            r#"{{"version":1,"op":"submit","request_id":"{}","spec":{{"steps":[{{"program":"cat","args":[],"inputs":[]}},{{"program":"uniq","program":"other","args":[],"inputs":["step:1"]}}]}}}}"#,
            id
        );
        assert!(next(&mut format!("{}\n", duplicate).as_bytes()).is_err());
    }
    #[test]
    fn result_requires_exact_prior_request_and_valid_receipt() {
        for extra in [false, true] {
            let (mut host, guest) = pair();
            let query = json!({"version":1,"op":"result","request_id":ID});
            let mut input = Cursor::new(line(ID) + &query.to_string() + "\n");
            let peer = thread::spawn(move || {
                receive(&mut host);
                receipt(&mut host, ID, S1);
                assert_eq!(receive(&mut host), json!({"sequence":S1,"request":query}));
                let mut reply = json!({"sequence":S2,"receipt":{"execution_supported":false,"request_id":ID,"status":"owner-result","outcome":"failed"}});
                reply["receipt"]["owner_text"] = json!(r#"Ответ "да" \ OK"#);
                if extra {
                    reply["receipt"]["stdout"] = json!("secret");
                }
                let raw = serde_json::to_vec(&reply).unwrap();
                host.write_all(&(raw.len() as u32).to_be_bytes()).unwrap();
                host.write_all(&raw).unwrap();
            });
            let mut out = Vec::new();
            assert_eq!(
                serve(&mut input, &mut out, || Ok((guest, || {}))).is_ok(),
                !extra
            );
            peer.join().unwrap();
            let replies = statuses(out);
            assert_eq!(
                replies[1]["status"],
                if extra {
                    "outcome-unknown"
                } else {
                    "owner-result"
                }
            );
            assert!(!replies[1].to_string().contains("secret"));
            if extra {
                assert!(replies[1].get("owner_text").is_none());
            } else {
                assert_eq!(replies[1]["owner_text"], r#"Ответ "да" \ OK"#);
            }
        }
    }
    #[test]
    fn one_foreground_transport_for_two_exact_requests() {
        let (mut host, guest) = pair();
        let peer = thread::spawn(move || {
            assert_eq!(
                receive(&mut host),
                json!({"sequence":null,"request":request(ID)})
            );
            receipt(&mut host, ID, S1);
            assert_eq!(
                receive(&mut host),
                json!({"sequence":S1,"request":request(ID2)})
            );
            receipt(&mut host, ID2, S2);
            eof(&mut host);
        });
        let mut input = Cursor::new(line(ID) + &line(ID2));
        let mut out = Vec::new();
        let opens = Cell::new(0);
        let deadlines = Cell::new(0);
        serve(&mut input, &mut out, || {
            opens.set(opens.get() + 1);
            Ok((guest, || deadlines.set(deadlines.get() + 1)))
        })
        .unwrap();
        assert_eq!(opens.get(), 1);
        assert_eq!(deadlines.get(), 2);
        peer.join().unwrap();
        assert_eq!(
            statuses(out),
            vec![
                status("queued-not-executed", Some(ID)),
                status("queued-not-executed", Some(ID2))
            ]
        );
    }
    #[test]
    fn malformed_or_oversized_first_input_never_opens() {
        let valid = line(ID);
        let cases = [
            valid.trim_end().to_owned(),
            "\n".to_owned(),
            "[]\n".to_owned(),
            valid.replace("\"version\":1", "\"version\":1,\"version\":1"),
            valid.replace("\"version\":1", "\"version\":1,\"project\":\"secret\""),
            valid.replace("\"/bin/cat\"", "\"/bin/../cat\""),
            valid.replace(ID, "bad"),
            valid.replace("\"submit\"", "\"execute\""),
            format!("{}\n", "x".repeat(MAX_FRAME + 1)),
        ];
        for raw in cases {
            let mut input = Cursor::new(raw);
            let mut out = Vec::new();
            assert!(
                serve::<UnixStream, fn()>(&mut input, &mut out, || panic!("unexpected open"))
                    .is_err()
            );
            assert_eq!(statuses(out), vec![status("invalid-request", None)]);
        }
        let mut input = Cursor::new(Vec::<u8>::new());
        let mut out = Vec::new();
        serve::<UnixStream, fn()>(&mut input, &mut out, || panic!("unexpected open")).unwrap();
        assert!(out.is_empty());
    }
    #[test]
    fn partial_response_drops_channel_and_ignores_next_input() {
        let (mut host, guest) = pair();
        let peer = thread::spawn(move || {
            assert_eq!(
                receive(&mut host),
                json!({"sequence":null,"request":request(ID)})
            );
            host.write_all(&[0, 0]).unwrap();
            host.shutdown(std::net::Shutdown::Write).unwrap();
            eof(&mut host);
        });
        let mut input = Cursor::new(line(ID) + &line(ID2));
        let mut out = Vec::new();
        let deadline = Cell::new(0);
        assert!(serve(&mut input, &mut out, || Ok(
            (guest, || deadline.set(deadline.get() + 1))
        ))
        .is_err());
        assert_eq!(deadline.get(), 1);
        assert_eq!(statuses(out), vec![status("outcome-unknown", Some(ID))]);
        peer.join().unwrap();
    }
    #[test]
    fn duplicate_id_and_open_failure_are_local_nonexecution_statuses() {
        let (mut host, guest) = pair();
        let peer = thread::spawn(move || {
            assert_eq!(
                receive(&mut host),
                json!({"sequence":null,"request":request(ID)})
            );
            receipt(&mut host, ID, S1);
            eof(&mut host);
        });
        let mut input = Cursor::new(line(ID) + &line(ID) + &line(ID2));
        let mut out = Vec::new();
        assert!(serve(&mut input, &mut out, || Ok((guest, || {}))).is_err());
        peer.join().unwrap();
        assert_eq!(
            statuses(out),
            vec![
                status("queued-not-executed", Some(ID)),
                status("duplicate-request", Some(ID))
            ]
        );
        let mut input = Cursor::new(line(ID));
        let mut out = Vec::new();
        assert!(serve::<UnixStream, fn()>(&mut input, &mut out, || Err(
            io::ErrorKind::PermissionDenied.into()
        ))
        .is_err());
        assert_eq!(statuses(out), vec![status("channel-unavailable", Some(ID))]);
    }
    #[test]
    fn only_direct_canonical_virtio_character_device_names() {
        use std::path::Path;
        for p in ["/dev/vport0p1", "/dev/vport23p45"] {
            assert!(canonical_device_name(Path::new(p)).is_some());
        }
        for p in [
            "/dev/null",
            "/dev/tty",
            "/dev/virtio-ports/org.lyra.shell-proposal",
            "/dev/./vport0p1",
            "/dev/vport00p1",
            "/dev/vport0p01",
            "/dev/vport4294967296p1",
            "/dev/vport0p1p2",
            "dev/vport0p1",
            "/tmp/vport0p1",
            "/dev/vport0p1/",
            "/dev/vport0p-1",
        ] {
            assert!(canonical_device_name(Path::new(p)).is_none(), "{p}");
        }
    }
}
