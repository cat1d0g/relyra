//! Isolated staged dynamic RAW guest refresh prerequisite. Not registered
//! by the default relay: production retains its additive refresh behavior.
//! Use only with a trusted explicit fixture whose initial catalog contains
//! required base mounts and whose host retains stable revoked-key tombstones.
//! Missing optional rows are detach instructions, not new authority. Host
//! still independently denies every operation on a retired wire key.
use super::{casefold, invalid, parse, Manifest, Share};
use serde_json::Value;
use std::{io, sync::Arc};

/// Explicit fixture-only manifest marker, absent from the existing
/// production protocol. Require it on every marked refresh. The existing
/// strict parser still owns all name/key/username/writable validation.
pub(crate) struct MarkedManifest {
    pub(crate) manifest: Manifest,
    required: Vec<[u8; 16]>,
}
pub(crate) fn parse_marked(data: &[u8]) -> io::Result<MarkedManifest> {
    // Exact staged marker prefix. The required base key list comes from
    // the same trusted complete host catalog, not name heuristics; retain
    // it across refresh and allow a fresh relay after an optional attach.
    let body = data
        .strip_prefix(b"{\"fixture_revocation\":true,")
        .ok_or_else(invalid)?;
    let mut plain = Vec::with_capacity(body.len() + 1);
    plain.push(b'{');
    plain.extend_from_slice(body);
    let mut value: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
    if value.get("username").and_then(Value::as_str) != Some("ubuntu") {
        return Err(invalid());
    }
    let keys = value
        .as_object_mut()
        .ok_or_else(invalid)?
        .remove("fixture_required")
        .ok_or_else(invalid)?;
    let items = keys.as_array().ok_or_else(invalid)?;
    if items.is_empty() || items.len() > 128 {
        return Err(invalid());
    }
    let required = items
        .iter()
        .map(|key| {
            key.as_str()
                .ok_or_else(invalid)?
                .as_bytes()
                .try_into()
                .map_err(|_| invalid())
        })
        .collect::<io::Result<Vec<[u8; 16]>>>()?;
    let manifest = parse(&serde_json::to_vec(&value).map_err(|_| invalid())?)?;
    if required.len() > manifest.shares.len()
        || !required
            .iter()
            .zip(&manifest.shares)
            .all(|(key, row)| key == &row.key)
    {
        return Err(invalid());
    }
    Ok(MarkedManifest { manifest, required })
}

struct Known {
    share: Share,
    required: bool,
    active: bool,
}
/// One guest daemon generation. Bound historical identities and reserve
/// retired key/name forever until daemon exit. Failed mount attempts can
/// be retried only for keys still listed in `desired()` after reconciliation.
pub struct RevocableManifest {
    generation: Arc<()>,
    epoch: u64,
    username: String,
    known: Vec<Known>,
    desired: Vec<Share>,
}
/// Plan produced before touching kernel mounts or the guest map. Integration
/// must detach only the exact existing revoked mount (if any), close its
/// own FUSE FD, republish map without that name, then accept the plan. No
/// path submitted by a peer other than the validated private host catalog.
/// If detach/map publication is uncertain, fail closed; do not install a
/// replacement or silently recertify an old descriptor.
pub struct RefreshPlan {
    generation: Arc<()>,
    epoch: u64,
    retire: Vec<Share>,
    add: Vec<Share>,
    desired: Vec<Share>,
}
impl RefreshPlan {
    pub fn retire(&self) -> &[Share] {
        &self.retire
    }
    pub fn desired(&self) -> &[Share] {
        &self.desired
    }
}
impl RevocableManifest {
    pub fn new(initial: &[u8]) -> io::Result<Self> {
        let MarkedManifest { manifest, required } = parse_marked(initial)?;
        let known = manifest
            .shares
            .iter()
            .cloned()
            .map(|share| Known {
                required: required.contains(&share.key),
                share,
                active: true,
            })
            .collect();
        Ok(Self {
            generation: Arc::new(()),
            epoch: 0,
            username: manifest.username,
            known,
            desired: manifest.shares,
        })
    }
    pub fn desired(&self) -> &[Share] {
        &self.desired
    }
    pub(crate) fn is_optional(&self, key: &[u8; 16]) -> bool {
        self.known
            .iter()
            .any(|row| row.active && !row.required && &row.share.key == key)
    }
    /// A complete strictly parsed catalog, not a partial read or ADD-only
    /// diff. Existing base rows must still match exactly. A previously
    /// retired key or collided old name is an invalid resurrection, even if
    /// its public row is byte-identical. No reuse within a daemon generation.
    pub fn prepare(&mut self, data: &[u8]) -> io::Result<RefreshPlan> {
        let MarkedManifest { manifest, required } = parse_marked(data)?;
        if manifest.username != self.username
            || !self
                .known
                .iter()
                .filter(|row| row.required)
                .map(|row| row.share.key)
                .eq(required)
        {
            return Err(invalid());
        }
        let mut add = Vec::new();
        let mut retire = Vec::new();
        for row in &manifest.shares {
            if let Some(known) = self.known.iter().find(|old| old.share.key == row.key) {
                if !known.active || known.share != *row {
                    return Err(invalid());
                }
            } else {
                if self.known.len() + add.len() >= 128
                    || self
                        .known
                        .iter()
                        .any(|old| casefold(&old.share.name) == casefold(&row.name))
                {
                    return Err(invalid());
                }
                add.push(row.clone());
            }
        }
        for known in self.known.iter().filter(|known| known.active) {
            if !manifest.shares.iter().any(|row| row.key == known.share.key) {
                if known.required {
                    return Err(invalid());
                }
                retire.push(known.share.clone());
            }
        }
        // Host stable slots retain the order of the surviving base/optional
        // rows and append any new rows; no malicious catalog reorder.
        let expected = self
            .desired
            .iter()
            .filter(|r| !retire.iter().any(|x| x.key == r.key))
            .chain(add.iter());
        if !expected.eq(manifest.shares.iter()) {
            return Err(invalid());
        }
        self.known
            .try_reserve(add.len())
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        Ok(RefreshPlan {
            generation: self.generation.clone(),
            epoch: self.epoch,
            retire,
            add,
            desired: manifest.shares,
        })
    }
    pub fn publish(&mut self, plan: RefreshPlan) -> io::Result<()> {
        if !Arc::ptr_eq(&plan.generation, &self.generation) || plan.epoch != self.epoch {
            return Err(invalid());
        }
        let epoch = self.epoch.checked_add(1).ok_or_else(invalid)?;
        for row in plan.retire {
            let known = self
                .known
                .iter_mut()
                .find(|old| old.share.key == row.key)
                .expect("prepared known row");
            known.active = false;
        }
        self.known.extend(plan.add.into_iter().map(|share| Known {
            share,
            required: false,
            active: true,
        }));
        self.desired = plan.desired;
        // Epoch is not a wire identifier; no rollover or replay.
        self.epoch = epoch;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn row(key: &str, name: &str, writable: bool) -> serde_json::Value {
        json!({"key":key,"name":name,"writable":writable})
    }
    fn body(rows: &[serde_json::Value]) -> Vec<u8> {
        // Emit the same exact fixture prefix as host marked_catalog, then
        // a complete marked catalog with one initial required key.
        let plain = serde_json::to_vec(
            &json!({"fixture_required":[rows[0]["key"].clone()],"username":"ubuntu","shares":rows}),
        )
        .unwrap();
        [b"{\"fixture_revocation\":true,".as_slice(), &plain[1..]].concat()
    }
    #[test]
    fn optional_disappears_never_reappears_base_and_other_remain() {
        let base = row("aaaaaaaaaaaaaaaa", "base", true);
        let child = row("bbbbbbbbbbbbbbbb", "child", true);
        let other = row("cccccccccccccccc", "other", false);
        let mut m = RevocableManifest::new(&body(std::slice::from_ref(&base))).unwrap();
        assert!(RevocableManifest::new(
            &serde_json::to_vec(&json!({"username":"ubuntu","shares":[base.clone()]})).unwrap()
        )
        .is_err());
        let plan = m
            .prepare(&body(&[base.clone(), child.clone(), other.clone()]))
            .unwrap();
        assert_eq!(plan.desired().len(), 3);
        assert!(plan.retire().is_empty());
        m.publish(plan).unwrap();
        let removed = m.prepare(&body(&[base.clone(), other.clone()])).unwrap();
        assert_eq!(removed.retire().len(), 1);
        assert_eq!(removed.retire()[0].key, *b"bbbbbbbbbbbbbbbb");
        m.publish(removed).unwrap();
        assert_eq!(m.desired().len(), 2);
        assert!(m
            .prepare(&body(&[base.clone(), other.clone(), child]))
            .is_err());
        assert!(m
            .prepare(&body(&[
                base.clone(),
                other.clone(),
                row("dddddddddddddddd", "CHILD", true)
            ]))
            .is_err());
        assert!(m.prepare(&body(std::slice::from_ref(&other))).is_err());
        assert!(m
            .prepare(&body(&[
                base.clone(),
                row("cccccccccccccccc", "other", true)
            ]))
            .is_err());
        assert!(m.prepare(&body(&[other.clone(), base.clone()])).is_err());
        assert!(m.prepare(b"{").is_err());
        let plan = m
            .prepare(&body(&[base, other, row("eeeeeeeeeeeeeeee", "new", true)]))
            .unwrap();
        m.publish(plan).unwrap();
        assert_eq!(m.desired().len(), 3);
    }
    #[test]
    fn stale_cross_generation_and_lifetime_cap() {
        let base = row("aaaaaaaaaaaaaaaa", "base", true);
        let initial = body(std::slice::from_ref(&base));
        let mut a = RevocableManifest::new(&initial).unwrap();
        let mut b = RevocableManifest::new(&initial).unwrap();
        let wrong = a.prepare(&initial).unwrap();
        assert!(b.publish(wrong).is_err());
        let old = a.prepare(&initial).unwrap();
        let new = a.prepare(&initial).unwrap();
        a.publish(new).unwrap();
        assert!(a.publish(old).is_err());
        for i in 1..128 {
            let added = row(&format!("{i:016x}"), &format!("child-{i}"), false);
            let p = a.prepare(&body(&[base.clone(), added])).unwrap();
            a.publish(p).unwrap();
            let p = a.prepare(&initial).unwrap();
            a.publish(p).unwrap();
        }
        assert!(a
            .prepare(&body(&[base, row("ffffffffffffffff", "other", true)]))
            .is_err());
    }
    #[test]
    fn restarted_relay_with_attached_checkout_keeps_explicit_base_scope() {
        let base = row("aaaaaaaaaaaaaaaa", "base", true);
        let child = row("bbbbbbbbbbbbbbbb", "child", false);
        let mut m = RevocableManifest::new(&body(&[base.clone(), child.clone()])).unwrap();
        assert!(!m.is_optional(b"aaaaaaaaaaaaaaaa"));
        assert!(m.is_optional(b"bbbbbbbbbbbbbbbb"));
        let plain =
            serde_json::to_vec(&json!({"username":"ubuntu", "shares":[base.clone()]})).unwrap();
        assert!(m.prepare(&plain).is_err());
        let mut wrong=serde_json::to_vec(&json!({"fixture_required":[base["key"].clone(),child["key"].clone()],"username":"ubuntu","shares":[base.clone(),child]})).unwrap();
        let marked = [b"{\"fixture_revocation\":true,".as_slice(), &wrong[1..]].concat();
        assert!(m.prepare(&marked).is_err());
        wrong.clear();
        let p = m.prepare(&body(std::slice::from_ref(&base))).unwrap();
        assert_eq!(p.retire()[0].key, *b"bbbbbbbbbbbbbbbb");
        m.publish(p).unwrap();
        assert!(!m.is_optional(b"bbbbbbbbbbbbbbbb"));
    }
    #[test]
    fn reserved_skill_is_required_and_checkout_tombstone_never_reaches_it() {
        let base = row("aaaaaaaaaaaaaaaa", "base", true);
        let skill = row("0000000000000001", ".lyra-skills", false);
        let child = row("bbbbbbbbbbbbbbbb", "child", true);
        let marked = |rows: &[Value], required: &[&str]| {
            let plain = serde_json::to_vec(
                &json!({"fixture_required":required,"username":"ubuntu","shares":rows}),
            )
            .unwrap();
            [b"{\"fixture_revocation\":true,".as_slice(), &plain[1..]].concat()
        };
        let required = ["aaaaaaaaaaaaaaaa", "0000000000000001"];
        let initial = marked(&[base.clone(), skill.clone()], &required);
        let mut m = RevocableManifest::new(&initial).unwrap();
        assert!(!m.is_optional(b"0000000000000001"));
        let add = m
            .prepare(&marked(
                &[base.clone(), skill.clone(), child.clone()],
                &required,
            ))
            .unwrap();
        m.publish(add).unwrap();
        assert!(m.is_optional(b"bbbbbbbbbbbbbbbb"));
        let retire = m.prepare(&initial).unwrap();
        assert_eq!(retire.retire().len(), 1);
        assert_eq!(retire.retire()[0].key, *b"bbbbbbbbbbbbbbbb");
        m.publish(retire).unwrap();
        assert!(m
            .prepare(&marked(&[base.clone(), skill.clone(), child], &required))
            .is_err());
        assert!(m
            .prepare(&marked(std::slice::from_ref(&base), &required[..1]))
            .is_err());
        assert!(m
            .prepare(&marked(
                &[skill.clone(), base.clone()],
                &["0000000000000001", "aaaaaaaaaaaaaaaa"]
            ))
            .is_err());
        assert!(m
            .prepare(&marked(
                &[base, row("0000000000000001", ".lyra-skills", true)],
                &required
            ))
            .is_err());
    }
}
