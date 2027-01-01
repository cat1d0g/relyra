//! Explicit ordinary catalog update. The host revokes wire access first;
//! the guest may only detach the exact old mounts and apply the new catalog.
//! No reuse of wire keys within a daemon generation, even for the same path.
use super::{invalid, parse_value, Manifest, Share};
use serde_json::Value;
use std::{collections::HashSet, io};
const SKILL: [u8; 16] = *b"0000000000000001";
const MARKER: &[u8] = b"{\"ordinary_live\":true,";
pub(crate) fn parse_live(data: &[u8]) -> io::Result<Manifest> {
    let rest = data.strip_prefix(MARKER).ok_or_else(invalid)?;
    let mut plain = vec![b'{'];
    plain.extend_from_slice(rest);
    let value: Value = serde_json::from_slice(&plain).map_err(|_| invalid())?;
    let result = parse_value(value, true)?;
    if result.username != "ubuntu"
        || result.shares.iter().any(|row| {
            row.key == SKILL && (row.name != ".lyra-skills" || row.common || row.writable)
        })
    {
        return Err(invalid());
    }
    Ok(result)
}
#[derive(Clone)]
pub(crate) struct LiveManifest {
    desired: Vec<Share>,
    retired: HashSet<[u8; 16]>,
}
impl LiveManifest {
    pub(crate) fn new(data: &[u8]) -> io::Result<Self> {
        Ok(Self {
            desired: parse_live(data)?.shares,
            retired: HashSet::new(),
        })
    }
    pub(crate) fn desired(&self) -> &[Share] {
        &self.desired
    }
    pub(crate) fn can_retire(&self, key: &[u8; 16]) -> bool {
        key != &SKILL && self.desired.iter().any(|row| &row.key == key)
    }
    /// A complete update, not a patch. Reusing an old key or changing its
    /// row is a protocol failure. Prepare must not mutate current state.
    pub(crate) fn prepare(&self, data: &[u8]) -> io::Result<(Vec<Share>, Self)> {
        let next = parse_live(data)?.shares;
        let mut retired = self.retired.clone();
        let mut removed = Vec::new();
        for row in &self.desired {
            if let Some(new) = next.iter().find(|r| r.key == row.key) {
                if new != row {
                    return Err(invalid());
                }
            } else {
                if row.key == SKILL {
                    return Err(invalid());
                }
                retired.insert(row.key);
                removed.push(row.clone());
            }
        }
        if next.iter().any(|r| retired.contains(&r.key)) || next.len() + retired.len() > 128 {
            return Err(invalid());
        }
        Ok((
            removed,
            Self {
                desired: next,
                retired,
            },
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn marked(rows: Vec<Value>) -> Vec<u8> {
        format!(
            "{{\"ordinary_live\":true,\"username\":\"ubuntu\",\"shares\":{}}}",
            serde_json::to_string(&rows).unwrap()
        )
        .into_bytes()
    }
    fn row(key: &str, name: &str, common: bool) -> Value {
        let mut v = json!({"key":key,"name":name,"writable":false});
        if common {
            v["common"] = true.into();
        }
        v
    }
    #[test]
    fn full_updates_allow_common_and_empty_but_not_changed_or_reused_key() {
        let a = row("aaaaaaaaaaaaaaaa", "First Folder", false);
        let b = row("bbbbbbbbbbbbbbbb", "Другой 🚀", true);
        let initial = marked(vec![a.clone()]);
        assert!(super::super::parse(&initial).is_err());
        let state = LiveManifest::new(&initial).unwrap();
        assert!(state.can_retire(b"aaaaaaaaaaaaaaaa"));
        let (removed, next) = state.prepare(&marked(vec![b.clone()])).unwrap();
        assert_eq!(removed[0].name, "First Folder");
        assert_eq!(next.desired()[0].name, "Другой 🚀");
        assert_eq!(state.desired()[0].name, "First Folder");
        assert!(next.prepare(&marked(vec![a.clone()])).is_err());
        assert!(state
            .prepare(&marked(vec![row("aaaaaaaaaaaaaaaa", "Changed", false)]))
            .is_err());
        assert!(state
            .prepare(b"{\"username\":\"ubuntu\",\"shares\":[]}")
            .is_err());
        let (removed, empty) = next.prepare(&marked(vec![])).unwrap();
        assert_eq!(removed.len(), 1);
        assert!(empty.desired().is_empty());
        assert!(empty.prepare(&marked(vec![b])).is_err());
    }
    #[test]
    fn fixed_reserved_skill_cannot_be_removed_or_changed() {
        let skill = row("0000000000000001", ".lyra-skills", false);
        let state = LiveManifest::new(&marked(vec![skill.clone()])).unwrap();
        assert!(!state.can_retire(&SKILL));
        assert!(state.prepare(&marked(vec![])).is_err());
        assert!(LiveManifest::new(&marked(vec![row("0000000000000001", "Wrong", false)])).is_err());
        assert!(state.prepare(&marked(vec![skill])).is_ok());
    }
}
