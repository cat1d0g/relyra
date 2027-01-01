//! An isolated VM proposal domain. A host-side endpoint is bound
//! to one explicitly selected current generation + project. Guest bytes never
//! carry a VM, project, source identity, scope credential, or execution right.
//! The caller MUST establish and refresh live witnesses under the owner guard
//! from the real pinned QEMU peer + mount receipt before calling this module.
use super::{shell_proposal::Spec, vm_store::Share};
use crate::{
    error::{Error, Result},
    projects::Project,
    vm_registry::valid_vm_name,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::Path,
};

const DENIED: Error = Error::Project("VM Host Shell proposal scope unavailable");
const SCOPES: usize = 16;
const PENDING: usize = 4;
const SEEN: usize = 16;
const FRAME: usize = 32_000;
// Only explicit owner-authored reports may use the larger reply frame.
// 4096 bytes of text can at most double when JSON-escaped.
const OWNER_TEXT_LIMIT: usize = 4096;
const OWNER_REPLY_FRAME: usize = 9216;

/// Host-only witness, never deserialized or sent to the guest. The caller
/// supplies the verified registration and exact attached share, not guest
/// metadata. Equality includes raw saved share mode/filter policy.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Attached {
    vm: String,
    generation: u64,
    pid: u32,
    registration: (u64, u64),
    revision: String,
    share: Share,
    target: String,
}
impl Attached {
    pub(super) fn capture(
        vm: &str,
        generation: u64,
        pid: u32,
        registration: (u64, u64),
        revision: &str,
        project: &Project,
        attached: &Share,
    ) -> Result<Self> {
        if !valid_vm_name(vm)
            || generation == 0
            || pid == 0
            || revision.is_empty()
            || revision.len() > 128
            || !project.shared
            || attached.common()
            || !crate::projects::hex_lower(&project.key, 16, 16)
            || project.key != attached.key
            || project.identity != attached.identity
            || Path::new(&project.root) != attached.path
            || project.name != attached.name
            || project.target != format!("/home/ubuntu/projects/{}", attached.name)
            || attached.public()["filters"]["private"] != true
        {
            return Err(DENIED);
        }
        Ok(Self {
            vm: vm.into(),
            generation,
            pid,
            registration,
            revision: revision.into(),
            share: attached.clone(),
            target: project.target.clone(),
        })
    }
}

/// A distinct host-internal endpoint lifetime. The nonce never crosses the
/// guest wire and does not authenticate any guest agent.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Endpoint(String);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    op: String,
    request_id: String,
    spec: Spec,
}
impl Request {
    fn parse(raw: &[u8]) -> Result<Self> {
        if raw.len() > FRAME {
            return Err(Error::Invalid);
        }
        let value = crate::strict_json::parse(raw).map_err(|_| Error::Invalid)?;
        if !Spec::object_shape(&value["spec"]) {
            return Err(Error::Invalid);
        }
        let r: Self = serde_json::from_value(value).map_err(|_| Error::Invalid)?;
        if r.version != 1
            || r.op != "submit"
            || !crate::projects::hex_lower(&r.request_id, 32, 32)
            || !r.spec.valid()
        {
            return Err(Error::Invalid);
        }
        Ok(r)
    }
}
fn allowed_outcome(s: &str) -> bool {
    matches!(s, "succeeded" | "failed" | "cancelled" | "declined")
}
pub(in crate::owner) fn valid_owner_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= OWNER_TEXT_LIMIT
        && s.chars()
            .all(|c| matches!(c, ' '..='~' | 'А'..='я' | 'ё' | 'Ё' | '\n' | '\t'))
}
fn owner_reply(id: &str, outcome: &str, owner_text: Option<&str>) -> Result<Value> {
    if !allowed_outcome(outcome) || owner_text.is_some_and(|s| !valid_owner_text(s)) {
        return Err(DENIED);
    }
    let mut reply = json!({"status":"owner-result","outcome":outcome,"request_id":id,"execution_supported":false});
    if let Some(text) = owner_text {
        reply["owner_text"] = json!(text);
    }
    Ok(reply)
}
struct Scope {
    attached: Attached,
    pending: BTreeMap<String, Spec>,
    seen: BTreeSet<String>,
    replies: BTreeMap<String, Value>,
}
#[derive(Default)]
pub(super) struct Inbox(BTreeMap<Endpoint, Scope>);
impl Inbox {
    /// Only the future authenticated owner integration may call bind.
    /// Exactly one project per VM endpoint; no guest-side project selection.
    pub(super) fn bind_owner(
        &mut self,
        current: &Attached,
        _permit: &crate::desktop_authority::OwnerPermit,
    ) -> Result<Endpoint> {
        self.bind(current)
    }
    fn bind(&mut self, current: &Attached) -> Result<Endpoint> {
        if self.0.len() >= SCOPES || self.0.values().any(|s| s.attached.vm == current.vm) {
            return Err(DENIED);
        }
        let endpoint = Endpoint(crate::toolchain_registry::nonce()?);
        if self.0.contains_key(&endpoint) {
            return Err(DENIED);
        }
        self.0.insert(
            endpoint.clone(),
            Scope {
                attached: current.clone(),
                pending: Default::default(),
                seen: Default::default(),
                replies: Default::default(),
            },
        );
        Ok(endpoint)
    }
    /// Permanently retire stale scopes when a witness is absent or mismatched.
    /// A later restored share or restarted VM cannot resurrect old receipts.
    fn checked(&mut self, endpoint: &Endpoint, current: Option<&Attached>) -> Result<&mut Scope> {
        if self
            .0
            .get(endpoint)
            .is_some_and(|s| Some(&s.attached) != current)
        {
            self.0.remove(endpoint);
        }
        self.0.get_mut(endpoint).ok_or(DENIED)
    }
    pub(super) fn retain_current(&mut self, current: &[Attached]) {
        self.0.retain(|_, s| current.contains(&s.attached));
    }
    pub(super) fn revoke(&mut self, endpoint: &Endpoint) {
        self.0.remove(endpoint);
    }
    pub(super) fn owner_view(
        &mut self,
        endpoint: &Endpoint,
        current: Option<&Attached>,
    ) -> Result<Value> {
        let s = self.checked(endpoint, current)?;
        Ok(json!({
            "source":"unverified-vm-workload",
            "source_chat_verified":false,
            "execution_supported":false,
            "vm":s.attached.vm,
            "generation":s.attached.generation,
            "project":s.attached.share.key,
            "target":s.attached.target,
            "requests":s.pending.iter().map(|(id,spec)|json!({
                "request_id":id,"status":"draft-not-executed","spec":spec
            })).collect::<Vec<_>>(),
            "remaining":SEEN-s.seen.len(),
        }))
    }
    pub(super) fn dismiss(
        &mut self,
        endpoint: &Endpoint,
        current: Option<&Attached>,
        id: &str,
    ) -> Result<()> {
        self.checked(endpoint, current)?
            .pending
            .remove(id)
            .ok_or(DENIED)?;
        Ok(())
    }
    // Explicit owner report only. Never fetch command output or infer success.
    fn report(
        &mut self,
        endpoint: &Endpoint,
        current: &Attached,
        id: &str,
        outcome: &str,
        owner_text: Option<&str>,
    ) -> Result<()> {
        let s = self.checked(endpoint, Some(current))?;
        let reply = owner_reply(id, outcome, owner_text)?;
        s.pending.remove(id).ok_or(DENIED)?;
        s.replies.insert(id.to_owned(), reply);
        Ok(())
    }
    fn exchange(&mut self, endpoint: &Endpoint, current: &Attached, frame: &[u8]) -> Result<Value> {
        let input = crate::strict_json::parse(frame).map_err(|_| Error::Invalid)?;
        if input["op"] != "result" {
            return self.submit(endpoint, Some(current), frame);
        }
        let id = input["request_id"].as_str().ok_or(Error::Invalid)?;
        if !crate::projects::hex_lower(id, 32, 32)
            || input != json!({"version":1,"op":"result","request_id":id})
        {
            return Err(Error::Invalid);
        }
        let s = self.checked(endpoint, Some(current))?;
        if let Some(reply) = s.replies.remove(id) {
            return Ok(reply);
        }
        let status = if s.pending.contains_key(id) {
            "awaiting-owner"
        } else {
            "unavailable"
        };
        Ok(json!({"status":status,"request_id":id,"execution_supported":false}))
    }
    /// Commit only after the caller refreshes the exact live witness following
    /// the potentially blocking frame read, under the owner generation guard.
    /// Guest receipt contains only its own opaque ID and non-execution status.
    pub(super) fn submit(
        &mut self,
        endpoint: &Endpoint,
        current: Option<&Attached>,
        frame: &[u8],
    ) -> Result<Value> {
        let s = self.checked(endpoint, current)?;
        let r = Request::parse(frame)?;
        if s.pending.len() >= PENDING || s.seen.len() >= SEEN || s.seen.contains(&r.request_id) {
            return Err(DENIED);
        }
        s.seen.insert(r.request_id.clone());
        s.pending.insert(r.request_id.clone(), r.spec);
        Ok(
            json!({"status":"queued-not-executed","request_id":r.request_id,"execution_supported":false}),
        )
    }
}

/// Bounded, one-frame codec. Deliberately separate blocking read from submit
/// so caller can revalidate peer/owner/generation after reading. Transport
/// integration must set strict deadlines, one frame per connection, discard
/// trailing bytes, bound concurrent connections, and never retry a receipt.
pub(super) fn read_frame(stream: &mut impl Read) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix) as usize;
    if len == 0 || len > FRAME {
        return Err(Error::Invalid);
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body)?;
    Ok(body)
}
pub(super) fn write_receipt(stream: &mut impl Write, receipt: &Value) -> Result<()> {
    // Only the exact receipt shape may leave the owner. Never pass owner_view.
    let id = receipt["request_id"].as_str().ok_or(Error::Invalid)?;
    if !crate::projects::hex_lower(id, 32, 32)
        || *receipt
            != json!({
                "status":"queued-not-executed","request_id":id,"execution_supported":false
            })
    {
        return Err(Error::Invalid);
    }
    let body = serde_json::to_vec(receipt).map_err(|_| Error::Invalid)?;
    stream.write_all(&(body.len() as u32).to_be_bytes())?;
    stream.write_all(&body)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixStream, time::Duration};

    fn fixture() -> (Project, Share) {
        let p = Project {
            key: "a".repeat(16),
            root: "/Users/local/fixture".into(),
            name: "fixture".into(),
            target: "/home/ubuntu/projects/fixture".into(),
            identity: [1, 2],
            shared: true,
        };
        let s = Share::from_saved(json!({"key":p.key,"path":p.root,"device":1,"inode":2})).unwrap();
        (p, s)
    }
    pub(super) fn current() -> Attached {
        let (p, s) = fixture();
        Attached::capture("lyra-qemu-demo", 1, 100, (1, 3), "revision", &p, &s).unwrap()
    }
    pub(super) fn request(i: usize) -> Value {
        json!({"version":1,"op":"submit","request_id":format!("{i:032x}"),
            "spec":{"program":"/bin/cat","args":["input0"],"inputs":["a.txt"]}})
    }
    pub(super) fn wire(v: &Value) -> Vec<u8> {
        serde_json::to_vec(v).unwrap()
    }
    pub(super) fn pair() -> (UnixStream, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            s.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
        }
        (a, b)
    }
    pub(super) fn send(s: &mut UnixStream, body: &[u8]) {
        s.write_all(&(body.len() as u32).to_be_bytes()).unwrap();
        s.write_all(body).unwrap();
    }
    #[test]
    fn vm_shell_proposal_sequence_receives_one_exact_draft() {
        let c = current();
        let mut inbox = Inbox::default();
        let endpoint = inbox.bind(&c).unwrap();
        let mut r = request(1);
        let first = r["spec"].clone();
        let second = json!({"program":"uniq","args":["input0"],"inputs":["step:1"]});
        r["spec"] = json!({"steps":[first,second]});
        assert_eq!(
            inbox.submit(&endpoint, Some(&c), &wire(&r)).unwrap()["execution_supported"],
            false
        );
        assert!(inbox.submit(&endpoint, Some(&c), &wire(&r)).is_err());
        assert_eq!(
            inbox.owner_view(&endpoint, Some(&c)).unwrap()["requests"][0]["spec"],
            r["spec"]
        );
        let mut bad = request(2);
        bad["spec"] = json!({"steps":[first,{"program":"uniq","args":[],"inputs":["step:2"]}]});
        assert!(Request::parse(&wire(&bad)).is_err());
        bad["spec"] = json!({"steps":[first,["uniq",[],["step:1"]]]});
        assert!(Request::parse(&wire(&bad)).is_err());
    }
    #[test]
    fn vm_proposal_socketpair_exact_receipt_and_scope() {
        let c = current();
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        assert!(inbox.bind(&c).is_err());
        let (mut guest, mut host) = pair();
        send(&mut guest, &wire(&request(1)));
        let body = read_frame(&mut host).unwrap();
        let receipt = inbox.submit(&e, Some(&c), &body).unwrap();
        write_receipt(&mut host, &receipt).unwrap();
        let got = crate::strict_json::parse(&read_frame(&mut guest).unwrap()).unwrap();
        assert_eq!(
            got,
            json!({"status":"queued-not-executed","request_id":format!("{:032x}",1),"execution_supported":false})
        );
        let view = inbox.owner_view(&e, Some(&c)).unwrap();
        assert_eq!(view["source"], "unverified-vm-workload");
        assert_eq!(view["source_chat_verified"], false);
        assert_eq!(view["requests"][0]["spec"], request(1)["spec"]);
        assert!(write_receipt(&mut host, &view).is_err());
        let mut other = c.clone();
        other.vm = "lyra-qemu-other".into();
        let e2 = inbox.bind(&other).unwrap();
        assert!(inbox.submit(&e2, Some(&c), &body).is_err());
        assert!(inbox.owner_view(&e2, Some(&other)).is_err());
        assert_eq!(
            inbox.owner_view(&e, Some(&c)).unwrap()["requests"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn exact_owner_report_only_once_and_no_output() {
        let c = current();
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        let id = format!("{:032x}", 1);
        let poll = wire(&json!({"version":1,"op":"result","request_id":id}));
        inbox.exchange(&e, &c, &wire(&request(1))).unwrap();
        assert_eq!(
            inbox.exchange(&e, &c, &poll).unwrap()["status"],
            "awaiting-owner"
        );
        assert!(inbox.report(&e, &c, &id, "secret", None).is_err());
        assert!(inbox
            .report(&e, &c, &"0".repeat(32), "failed", None)
            .is_err());
        for invalid in ["", "  ", "bad\r", "a\u{202e}", &"я".repeat(2049)] {
            assert!(inbox.report(&e, &c, &id, "failed", Some(invalid)).is_err());
        }
        inbox.report(&e, &c, &id, "failed", None).unwrap();
        assert!(inbox.report(&e, &c, &id, "succeeded", None).is_err());
        assert_eq!(
            inbox.exchange(&e, &c, &poll).unwrap(),
            json!({"execution_supported":false,"request_id":id,"status":"owner-result","outcome":"failed"})
        );
        assert_eq!(
            inbox.exchange(&e, &c, &poll).unwrap()["status"],
            "unavailable"
        );
        assert!(inbox.exchange(&e, &c, &wire(&request(1))).is_err());
        let id = format!("{:032x}", 2);
        let poll = wire(&json!({"version":1,"op":"result","request_id":id}));
        inbox.exchange(&e, &c, &wire(&request(2))).unwrap();
        let text = &format!("{}\n\tОтвет", "\\".repeat(4080));
        inbox.report(&e, &c, &id, "succeeded", Some(text)).unwrap();
        assert!(inbox
            .report(&e, &c, &id, "failed", Some("changed"))
            .is_err());
        assert_eq!(
            inbox.exchange(&e, &c, &poll).unwrap(),
            json!({"execution_supported":false,"request_id":id,"status":"owner-result","outcome":"succeeded","owner_text":text})
        );
        assert_eq!(
            inbox.exchange(&e, &c, &poll).unwrap()["status"],
            "unavailable"
        );
        let id = format!("{:032x}", 3);
        let poll = wire(&json!({"version":1,"op":"result","request_id":id}));
        inbox.exchange(&e, &c, &wire(&request(3))).unwrap();
        inbox.report(&e, &c, &id, "failed", Some(text)).unwrap();
        let mut stale = c.clone();
        stale.generation += 1;
        assert!(inbox.exchange(&e, &stale, &poll).is_err());
        assert!(inbox.exchange(&e, &c, &poll).is_err());
    }
    #[test]
    fn vm_proposal_capacity_replay_and_lifetime() {
        let c = current();
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        for i in 0..PENDING {
            inbox.submit(&e, Some(&c), &wire(&request(i))).unwrap();
        }
        assert!(inbox
            .submit(&e, Some(&c), &wire(&request(PENDING)))
            .is_err());
        for i in 0..SEEN {
            if i >= PENDING {
                inbox.submit(&e, Some(&c), &wire(&request(i))).unwrap();
            }
            inbox.dismiss(&e, Some(&c), &format!("{i:032x}")).unwrap();
            assert!(inbox.submit(&e, Some(&c), &wire(&request(i))).is_err());
        }
        assert!(inbox.submit(&e, Some(&c), &wire(&request(SEEN))).is_err());
        inbox.revoke(&e);
        let fresh = inbox.bind(&c).unwrap();
        assert!(inbox.submit(&e, Some(&c), &wire(&request(1))).is_err());
        assert!(inbox.submit(&fresh, Some(&c), &wire(&request(1))).is_ok());
        inbox.retain_current(&[]);
        assert!(inbox.submit(&fresh, Some(&c), &wire(&request(2))).is_err());
    }
    #[test]
    fn vm_proposal_stale_witness_and_unshare() {
        let c = current();
        let (p, s) = fixture();
        let mut revoked = p.clone();
        revoked.shared = false;
        assert!(
            Attached::capture("lyra-qemu-demo", 1, 100, (1, 3), "revision", &revoked, &s).is_err()
        );
        revoked.shared = true;
        revoked.identity = [1, 4];
        assert!(
            Attached::capture("lyra-qemu-demo", 1, 100, (1, 3), "revision", &revoked, &s).is_err()
        );
        let mut altered = vec![];
        let mut x = c.clone();
        x.generation += 1;
        altered.push(x);
        let mut x = c.clone();
        x.pid += 1;
        altered.push(x);
        let mut x = c.clone();
        x.registration = (1, 4);
        altered.push(x);
        let mut x = c.clone();
        x.revision.push('2');
        altered.push(x);
        let mut x = c.clone();
        x.target.push('2');
        altered.push(x);
        let mut x = c.clone();
        x.share.mode = "read-write".into();
        altered.push(x);
        for x in altered {
            let mut inbox = Inbox::default();
            let e = inbox.bind(&c).unwrap();
            assert!(inbox.submit(&e, Some(&x), &wire(&request(1))).is_err());
            assert!(inbox.submit(&e, Some(&c), &wire(&request(1))).is_err());
        }
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        let (mut guest, mut host) = pair();
        send(&mut guest, &wire(&request(1)));
        let body = read_frame(&mut host).unwrap(); // grant lost while receiving
        assert!(inbox.submit(&e, None, &body).is_err());
        assert!(inbox.submit(&e, Some(&c), &body).is_err());
    }
    #[test]
    fn vm_proposal_rejects_spoof_fields_and_bad_frames() {
        let c = current();
        let mut inbox = Inbox::default();
        let e = inbox.bind(&c).unwrap();
        for field in [
            "vm",
            "project",
            "scope",
            "generation",
            "agent",
            "workspace",
            "ticket",
            "credentials",
        ] {
            let mut bad = request(1);
            bad[field] = json!("spoof");
            assert!(inbox.submit(&e, Some(&c), &wire(&bad)).is_err());
        }
        for op in ["approve", "list", "execute", "results"] {
            let mut bad = request(1);
            bad["op"] = json!(op);
            assert!(inbox.submit(&e, Some(&c), &wire(&bad)).is_err());
        }
        let mut bad = request(1);
        bad["spec"]["inputs"] = json!(["../escape"]);
        assert!(inbox.submit(&e, Some(&c), &wire(&bad)).is_err());
        assert!(Request::parse(br#"{"version":1,"version":1}"#).is_err());
        let (mut guest, mut host) = pair();
        guest
            .write_all(&((FRAME + 1) as u32).to_be_bytes())
            .unwrap();
        assert!(read_frame(&mut host).is_err());
        let (mut guest, mut host) = pair();
        guest.write_all(&4u32.to_be_bytes()).unwrap();
        guest.write_all(b"{}").unwrap();
        guest.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(read_frame(&mut host).is_err());
        assert!(inbox.owner_view(&e, Some(&c)).unwrap()["requests"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}

pub(super) mod worker;

pub(super) mod binding;
