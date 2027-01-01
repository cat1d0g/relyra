//! Fixed read-only guest diagnostics. No provider binaries, API calls,
//! accounts/usage, installs, daemon start/stop, repair or arbitrary command.
//! Actual transport remains the existing pinned local SSH generation and
//! its bounded child runner; this module exposes only a sealed query enum.
use crate::{
    error::{Error, Result},
    strict_json,
    vm_registry::valid_vm_name,
};
use serde_json::{json, Value};

const VERSION: &str = "0.22.3";
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GuestQuery {
    Tools,
    Extras,
    FixturePaseoAbsent,
    PaseoVersion,
    PaseoDaemon,
    PaseoMarker,
}
impl GuestQuery {
    // Fixed reviewed lifecycle paths from the existing local adapter.
    // This is the complete allowed set; neither a caller-supplied path nor
    // guest/frontend command string is converted into one of these values.
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::Tools => crate::qmp_registry::local_ssh_read::ToolGroup::Tools.command(),
            Self::Extras => crate::qmp_registry::local_ssh_read::ToolGroup::Extras.command(),
            Self::FixturePaseoAbsent => {
                r#"p="$HOME/.local/share/lyra-paseo/0.22.3/app/node_modules/.bin/paseo"; test ! -e "$p" && test ! -L "$p""#
            }
            Self::PaseoVersion => {
                r#"export PATH="$HOME/.local/share/lyra-paseo/0.22.3/node/bin:$HOME/.local/bin:$PATH"; unset PASEO_HOST PASEO_HOME; paseo="$HOME/.local/share/lyra-paseo/0.22.3/app/node_modules/.bin/paseo"; state="$HOME/.local/share/lyra-paseo/state"; test -x "$paseo" && "$paseo" --version"#
            }
            Self::PaseoDaemon => {
                r#"export PATH="$HOME/.local/share/lyra-paseo/0.22.3/node/bin:$HOME/.local/bin:$PATH"; unset PASEO_HOST PASEO_HOME; paseo="$HOME/.local/share/lyra-paseo/0.22.3/app/node_modules/.bin/paseo"; state="$HOME/.local/share/lyra-paseo/state"; "$paseo" --home "$state" daemon status --json"#
            }
            // Fixed file never returned to caller; parser compares just the
            // authorized worker/module marker. No general file read route.
            Self::PaseoMarker => {
                r#"state="$HOME/.local/share/lyra-paseo/state"; test -f "$state/lyra-worker" && test ! -L "$state/lyra-worker" && head -c 128 "$state/lyra-worker""#
            }
        }
    }
    pub(crate) fn timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Tools | Self::Extras | Self::PaseoMarker | Self::FixturePaseoAbsent => 12,
            Self::PaseoVersion => 30,
            Self::PaseoDaemon => 25,
        })
    }
}
/// Exact bound child transport must verify its current local pin/generation
/// before and after each query, and propagate uncertain child cleanup.
/// No stderr, credential data or arbitrary output is returned to the owner.
pub(crate) trait GuestRead {
    fn read(&mut self, query: GuestQuery) -> Result<ProbeReply>;
}
pub(crate) trait SyntheticGuestRead: GuestRead {
    fn failed_producer(&mut self) -> Result<ProbeReply>;
}
/// Fixture explicitly witnesses the upstream nonzero pipeline before the
/// positive minimal read; not a claim about a real daemon/service/policy.
pub(crate) fn synthetic_fixture_ready(
    reader: &mut impl SyntheticGuestRead,
    alias: &str,
) -> Result<Value> {
    let failed = reader.failed_producer()?;
    if failed.ok
        || crate::strict_json::parse(&failed.stdout).ok()
            != Some(
                json!({"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42}),
            )
    {
        return Err(Error::Project(
            "Synthetic producer failure was not confirmed",
        ));
    }
    let mut result = paseo_status(
        reader,
        alias,
        Some(ReviewedModuleDigest::new(
            super::status_fixture::MODULE_DIGEST,
        )),
    )?;
    if result["installed"] != true || result["running"] != true || result["guest_policy"] != true {
        return Err(Error::Project(
            "Synthetic readiness projection not confirmed",
        ));
    }
    result["synthetic_fixture"] = json!(true);
    Ok(result)
}
pub(crate) struct ProbeReply {
    ok: bool,
    stdout: Vec<u8>,
}
impl ProbeReply {
    pub(crate) fn checked(ok: bool, stdout: Vec<u8>) -> Result<Self> {
        if stdout.len() > MAX_OUTPUT {
            return Err(Error::Project("Local diagnostic output limit exceeded"));
        }
        Ok(Self { ok, stdout })
    }
    fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.stdout).ok()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToolGroup {
    Tools,
    Extras,
}
impl ToolGroup {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        match text {
            "tools" => Ok(Self::Tools),
            "extras" => Ok(Self::Extras),
            _ => Err(Error::Invalid),
        }
    }
    fn query(self) -> GuestQuery {
        match self {
            Self::Tools => GuestQuery::Tools,
            Self::Extras => GuestQuery::Extras,
        }
    }
    fn common(self) -> crate::qmp_registry::local_ssh_read::ToolGroup {
        match self {
            Self::Tools => crate::qmp_registry::local_ssh_read::ToolGroup::Tools,
            Self::Extras => crate::qmp_registry::local_ssh_read::ToolGroup::Extras,
        }
    }
}
pub(crate) fn tools(reader: &mut impl GuestRead, group: ToolGroup) -> Result<Value> {
    let reply = reader.read(group.query())?;
    group.common().parse_reply(reply.ok, &reply.stdout)
}

/// Supplied only by independently trusted package/admission for this exact
/// managed guest module; no digest guessed from output or request. No module
/// construction, patching or behavior change is performed by diagnostics.
#[derive(Clone, Copy)]
pub(crate) struct ReviewedModuleDigest([u8; 32]);
impl ReviewedModuleDigest {
    pub(crate) fn new(digest: [u8; 32]) -> Self {
        Self(digest)
    }
    fn name(self) -> String {
        format!("lyra-guest-{}.mjs", crate::hex(&self.0))
    }
}

/// Actual disposable fixture uses a clean stock offline guest. Refuse to
/// invoke an installed daemon/CLI in this proof, even if the cached image
/// unexpectedly contains one. The installed/running parser branch is
/// exercised with synthetic replies only until separately reviewed.
pub(crate) fn fixture_uninstalled_paseo(reader: &mut impl GuestRead, alias: &str) -> Result<Value> {
    if !reader.read(GuestQuery::FixturePaseoAbsent)?.ok {
        return Err(Error::Project(
            "Only uninstalled synthetic Paseo fixture is admitted",
        ));
    }
    if !valid_vm_name(alias) {
        return Err(Error::Invalid);
    }
    // Absence proof never executes a CLI, even if an entry appeared after
    // this observation. Installed/running branch is pure synthetic here.
    Ok(json!({"installed":false,"version":"","running":false,"address":format!("ssh://{alias}")}))
}
pub(crate) fn paseo_status(
    reader: &mut impl GuestRead,
    alias: &str,
    reviewed: Option<ReviewedModuleDigest>,
) -> Result<Value> {
    if !valid_vm_name(alias) {
        return Err(Error::Invalid);
    }
    let version = reader.read(GuestQuery::PaseoVersion)?;
    let installed = version.ok && version.text().is_some_and(|s| s.trim() == VERSION);
    let mut result = json!({"installed":installed,"version":if installed{VERSION}else{""},"running":false,"address":format!("ssh://{alias}")});
    if !installed {
        return Ok(result);
    }
    let status = reader.read(GuestQuery::PaseoDaemon)?;
    if !status.ok {
        return Ok(result);
    }
    let Ok(payload) = strict_json::parse(&status.stdout) else {
        return Ok(result);
    };
    let running = payload["localDaemon"] == "running"
        && payload["connectedDaemon"] == "reachable"
        && payload["listen"] == "127.0.0.1:6767";
    if !running {
        return Ok(result);
    }
    result["running"] = json!(true);
    result["guest_policy"] = json!(false);
    let Some(pid) = payload["workerPid"].as_u64().filter(|n| *n > 0) else {
        return Ok(result);
    };
    let Some(reviewed) = reviewed else {
        return Ok(result);
    };
    let expected = format!("{pid} {}", reviewed.name());
    let marker = reader.read(GuestQuery::PaseoMarker)?;
    // Historical shell command substitution drops trailing LF only. Do
    // not accept other whitespace or arbitrary marker/module contents.
    result["guest_policy"] = json!(
        marker.ok
            && marker.stdout.len() <= 128
            && marker
                .text()
                .is_some_and(|s| s.trim_end_matches('\n') == expected)
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    struct Fake(VecDeque<(GuestQuery, bool, Vec<u8>)>);
    impl Fake {
        fn new(rows: &[(GuestQuery, bool, &[u8])]) -> Self {
            Self(
                rows.iter()
                    .map(|(q, ok, s)| (*q, *ok, s.to_vec()))
                    .collect(),
            )
        }
    }
    impl GuestRead for Fake {
        fn read(&mut self, q: GuestQuery) -> Result<ProbeReply> {
            let (expected, ok, out) = self.0.pop_front().expect("unexpected diagnostic effect");
            assert_eq!(q, expected);
            ProbeReply::checked(ok, out)
        }
    }
    #[test]
    fn tools_exact_shape_and_bounded_output() {
        let mut f = Fake::new(&[(GuestQuery::Tools, true, b"rg\n 2049\n")]);
        assert_eq!(
            tools(&mut f, ToolGroup::parse("tools").unwrap()).unwrap(),
            json!({"installed":false,"version":"","missing":["rg"],"free_mib":2})
        );
        assert!(f.0.is_empty());
        let mut f = Fake::new(&[(GuestQuery::Extras, true, b" 4096\r\n")]);
        assert_eq!(
            tools(&mut f, ToolGroup::Extras).unwrap(),
            json!({"installed":true,"version":"Установлены","missing":[],"free_mib":4})
        );
        for (ok, out) in [
            (false, b"1024\n".as_slice()),
            (true, b"unknown\n1024\n"),
            (true, b"git\nno\n"),
            (true, b"\xff\n"),
            (true, b""),
            (true, b"18446744073709551616\n"),
        ] {
            let mut f = Fake::new(&[(GuestQuery::Tools, ok, out)]);
            assert!(tools(&mut f, ToolGroup::Tools).is_err());
        }
        assert!(ToolGroup::parse("codex").is_err());
        assert!(ProbeReply::checked(true, vec![0; MAX_OUTPUT + 1]).is_err());
    }
    #[test]
    fn paseo_exact_observation_no_repair_or_untrusted_marker() {
        let vm = "lyra-qemu-fixture";
        let mut f = Fake::new(&[(GuestQuery::PaseoVersion, false, b"not installed")]);
        assert_eq!(
            paseo_status(&mut f, vm, None).unwrap(),
            json!({"installed":false,"version":"","running":false,"address":"ssh://lyra-qemu-fixture"})
        );
        assert!(f.0.is_empty());
        for bad in [
            br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"0.0.0.0:6767"}"#
                .as_slice(),
            b"malformed",
            br#"{"localDaemon":"running","localDaemon":"stopped"}"#,
        ] {
            let mut f = Fake::new(&[
                (GuestQuery::PaseoVersion, true, b"0.22.3\n"),
                (GuestQuery::PaseoDaemon, true, bad),
            ]);
            let r = paseo_status(&mut f, vm, None).unwrap();
            assert_eq!(r["installed"], true);
            assert_eq!(r["running"], false);
            assert!(f.0.is_empty());
        }
        let valid=br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42}"#;
        let digest = ReviewedModuleDigest::new([7; 32]);
        let marker = format!("42 {}\n", digest.name());
        let mut f = Fake::new(&[
            (GuestQuery::PaseoVersion, true, b"0.22.3\n"),
            (GuestQuery::PaseoDaemon, true, valid),
            (GuestQuery::PaseoMarker, true, marker.as_bytes()),
        ]);
        assert_eq!(
            paseo_status(&mut f, vm, Some(digest)).unwrap(),
            json!({"installed":true,"version":"0.22.3","running":true,"address":"ssh://lyra-qemu-fixture","guest_policy":true})
        );
        assert!(f.0.is_empty());
        let mut f = Fake::new(&[
            (GuestQuery::PaseoVersion, true, b"0.22.3\n"),
            (GuestQuery::PaseoDaemon, true, valid),
        ]);
        assert_eq!(
            paseo_status(&mut f, vm, None).unwrap()["guest_policy"],
            false
        );
        assert!(f.0.is_empty());
        let mut f = Fake::new(&[
            (GuestQuery::PaseoVersion, true, b"0.22.3\n"),
            (GuestQuery::PaseoDaemon, true, valid),
            (GuestQuery::PaseoMarker, true, b"43 different-marker"),
        ]);
        assert_eq!(
            paseo_status(&mut f, vm, Some(digest)).unwrap()["guest_policy"],
            false
        );
        assert!(paseo_status(&mut Fake::new(&[]), "../../invalid", None).is_err());
    }
    #[test]
    fn disposable_proof_never_calls_an_installed_paseo() {
        let vm = "lyra-qemu-fixture";
        let mut f = Fake::new(&[(GuestQuery::FixturePaseoAbsent, false, b"")]);
        assert!(fixture_uninstalled_paseo(&mut f, vm).is_err());
        assert!(f.0.is_empty());
        let mut f = Fake::new(&[(GuestQuery::FixturePaseoAbsent, true, b"")]);
        assert_eq!(
            fixture_uninstalled_paseo(&mut f, vm).unwrap()["installed"],
            false
        );
        assert!(f.0.is_empty());
    }
    #[test]
    fn query_set_is_fixed_without_provider_or_mutation() {
        for q in [
            GuestQuery::Tools,
            GuestQuery::Extras,
            GuestQuery::FixturePaseoAbsent,
            GuestQuery::PaseoVersion,
            GuestQuery::PaseoDaemon,
            GuestQuery::PaseoMarker,
        ] {
            let text = q.command();
            assert!(
                !text.contains("--refresh")
                    && !text.contains("sudo")
                    && !text.contains("install")
                    && !text.contains("--login")
            );
            assert!(q.timeout().as_secs() <= 30);
        }
    }
}
