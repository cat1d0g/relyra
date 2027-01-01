//! Shared owner-side interpretation of per-VM CLI access records.
use crate::{
    error::{Error, Result},
    state::StateRoot,
    strict_json, vm_registry,
};
use serde_json::{json, Map, Value};

const INVALID: Error = Error::State("Invalid harness policy");

fn valid_provider(provider: &str) -> bool {
    matches!(provider, "codex" | "antigravity" | "claude" | "opencode")
}

fn validate_file(value: &Value) -> Result<()> {
    let file = value.as_array().filter(|a| a.len() == 2).ok_or(INVALID)?;
    let mode = file[1].as_u64().ok_or(INVALID)?;
    if file[0].as_u64().unwrap_or(0) == 0 || mode > 0o777 || mode & 0o100 == 0 {
        return Err(INVALID);
    }
    Ok(())
}

pub(crate) struct Policy(Map<String, Value>);

impl Policy {
    pub(crate) fn read(root: &StateRoot, name: &str) -> Result<Self> {
        Self::load(root, name).map(|(policy, _)| policy)
    }

    fn load(root: &StateRoot, name: &str) -> Result<(Self, Option<Vec<u8>>)> {
        if !vm_registry::valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let raw = root.read(&format!("vms/{name}/harnesses.json"))?;
        let policy = match &raw {
            None => Self(Map::new()),
            Some(bytes) => Self::parse(bytes)?,
        };
        Ok((policy, raw))
    }

    fn parse(raw: &[u8]) -> Result<Self> {
        let Some(Value::Object(entries)) = strict_json::parse_state(raw) else {
            return Err(INVALID);
        };
        for (provider, entry) in &entries {
            let item = entry.as_object().ok_or(INVALID)?;
            if !valid_provider(provider) || item.len() != 2 || !entry["pending"].is_boolean() {
                return Err(INVALID);
            }
            validate_file(&entry["file"])?;
        }
        Ok(Self(entries))
    }

    // None asks the controller to inspect an untracked CLI over SSH. A retry
    // must use the original mode, even if the guest already removed access.
    fn begin(&mut self, provider: &str, resume: bool, inspected: &[u8]) -> Result<Option<Value>> {
        if let Some(entry) = self.0.get_mut(provider) {
            if !inspected.is_empty() {
                return Err(Error::State("Harness policy changed"));
            }
            entry["pending"] = json!(true);
            return Ok(Some(entry["file"].clone()));
        }
        if resume {
            return Err(Error::Project("Харнесс уже разрешён"));
        }
        if inspected.is_empty() {
            return Ok(None);
        }
        let file = strict_json::parse(inspected).map_err(|_| INVALID)?;
        validate_file(&file)?;
        self.0.insert(provider.to_owned(), json!({"file":file,"pending":true}));
        Ok(Some(file))
    }

    fn finish(&mut self, provider: &str, resume: bool) -> Result<()> {
        let entry = self.0.get_mut(provider).ok_or(INVALID)?;
        if entry["pending"] != true {
            return Err(INVALID);
        }
        if resume {
            self.0.shift_remove(provider);
        } else {
            entry["pending"] = json!(false);
        }
        Ok(())
    }

    pub(crate) fn entries(self) -> Map<String, Value> {
        self.0
    }

    pub(crate) fn status(mut self) -> Value {
        for entry in self.0.values_mut() {
            *entry = json!(if entry["pending"] == true { "pending" } else { "paused" });
        }
        Value::Object(self.0)
    }
}

/// The body of a successful begin is the exact published revision. The
/// controller echoes it only after the pinned SSH command acknowledges.
pub(crate) fn transition(
    root: &StateRoot,
    name: &str,
    provider: &str,
    action: &str,
    finish: bool,
    body: &[u8],
) -> Result<(Value, Vec<u8>)> {
    if !valid_provider(provider) || !matches!(action, "pause" | "resume") {
        return Err(Error::Invalid);
    }
    let resume = action == "resume";
    let (mut policy, raw) = Policy::load(root, name)?;
    let reply = if finish {
        if raw.as_deref() != Some(body) {
            return Err(Error::State("Harness policy changed"));
        }
        policy.finish(provider, resume)?;
        json!({"ok":true})
    } else {
        let Some(file) = policy.begin(provider, resume, body)? else {
            return Ok((json!({"ok":true,"file":null}), Vec::new()));
        };
        json!({"ok":true,"file":file})
    };
    let encoded = serde_json::to_vec_pretty(&policy.0).map_err(|_| INVALID)?;
    root.publish_harness_policy(name, raw.as_deref(), &encoded)?;
    Ok((reply, if finish { Vec::new() } else { encoded }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_policy_preserves_identity_and_limits_public_fields() {
        let raw = br#"{"antigravity":{"file":[18446744073709551615,511],"pending":true},"opencode":{"file":[1,64],"pending":false}}"#;
        let policy = Policy::parse(raw).unwrap();
        assert_eq!(policy.0["antigravity"]["file"][0], u64::MAX);
        assert_eq!(policy.status(), json!({"antigravity":"pending","opencode":"paused"}));
    }

    #[test]
    fn harness_policy_retry_after_lost_ssh_and_resume() {
        let mut policy = Policy::parse(br#"{"claude":{"file":[1,64],"pending":false}}"#).unwrap();
        assert!(policy.begin("codex", true, b"").is_err());
        assert_eq!(policy.begin("codex", false, b"").unwrap(), None);
        assert!(policy.begin("codex", false, b"[1,0]").is_err());
        let file = Some(json!([15, 489]));
        assert_eq!(policy.begin("codex", false, b"[15,489]").unwrap(), file);
        let pending = serde_json::to_vec_pretty(&policy.0).unwrap();
        let mut retry = Policy::parse(&pending).unwrap();
        assert!(retry.begin("codex", false, b"[16,489]").is_err());
        assert_eq!(retry.begin("codex", false, b"").unwrap(), file);
        assert_eq!(serde_json::to_vec_pretty(&retry.0).unwrap(), pending);
        retry.finish("codex", false).unwrap();
        assert!(retry.finish("codex", true).is_err());
        assert_eq!(retry.begin("codex", true, b"").unwrap(), file);
        assert_eq!(retry.0["codex"]["pending"], true);
        retry.finish("codex", true).unwrap();
        assert_eq!(retry.status(), json!({"claude":"paused"}));
    }

    #[test]
    fn harness_policy_rejects_malformed_records() {
        for raw in [
            r#"{"unknown":{"file":[1,64],"pending":true}}"#,
            r#"{"codex":{"file":[1,64],"pending":true,"other":0}}"#,
            r#"{"codex":{"file":[1,64],"pending":1}}"#,
            r#"{"codex":{"file":[1,64],"pending":true,"pending":true}}"#,
            r#"{"codex":{"file":[true,64],"pending":true}}"#,
            r#"{"codex":{"file":[0,64],"pending":true}}"#,
            r#"{"codex":{"file":[1,64,1],"pending":true}}"#,
            r#"{"codex":{"file":[1,63],"pending":false}}"#,
            r#"{"codex":{"file":[1,576],"pending":false}}"#,
        ] {
            assert!(Policy::parse(raw.as_bytes()).is_err(), "{raw}");
        }
    }
}
