//! Only the explicit trusted status-filter fixture maps the existing
//! readiness parser to these fixed synthetic producer queries. No real CLI,
//! service, account, provider, usage, config, log, path argument or command.
use super::guest_status::GuestQuery;
use crate::error::{Error, Result};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StatusProbe {
    Version,
    Daemon,
    Marker,
    FailedProducer,
}
const DAEMON: &str = r#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42,"other":{"synthetic":"SYNTHETIC_IGNORED"}}"#;
pub(crate) const MODULE_DIGEST: [u8; 32] = [7; 32];
impl StatusProbe {
    pub(crate) fn for_read(query: GuestQuery) -> Result<Self> {
        match query {
            GuestQuery::PaseoVersion => Ok(Self::Version),
            GuestQuery::PaseoDaemon => Ok(Self::Daemon),
            GuestQuery::PaseoMarker => Ok(Self::Marker),
            _ => Err(Error::Invalid),
        }
    }
    pub(crate) fn command(self, digest: [u8; 32]) -> String {
        // Only hex from the already pinned asset digest is interpolated.
        // Fixed guest system path, root-owned single-link executable. Never
        // send unprojected producer data or raw stderr over the SSH channel.
        let digest = crate::hex(&digest);
        let mut command = format!(
            r#"set -eu; set -o pipefail; exec 2>/dev/null; p=/usr/local/sbin/lyra-status-filter-fixture; if ! test -f "$p" || test -L "$p" || ! test -x "$p" || ! test "$(stat -c '%u:%a:%h' "$p")" = 0:755:1 || ! printf '%s  %s\n' '{digest}' "$p" | sha256sum --check --status; then exit 255; fi; "#
        );
        let marker = format!("42 lyra-guest-{}.mjs", crate::hex(&MODULE_DIGEST));
        let producer = match self {
            Self::Version => "printf '%s\n' '0.22.3' | \"$p\" version".into(),
            Self::Daemon => format!("printf '%s\\n' '{DAEMON}' | \"$p\" daemon"),
            Self::Marker => format!("printf '%s\\n' '{marker}' | \"$p\" marker"),
            Self::FailedProducer => {
                format!("{{ printf '%s\\n' '{DAEMON}'; false; }} | \"$p\" daemon")
            }
        };
        command.push_str(&producer);
        command
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_modes_fixed_digest_and_upstream_failure() {
        assert_eq!(
            StatusProbe::for_read(GuestQuery::PaseoDaemon).unwrap(),
            StatusProbe::Daemon
        );
        assert!(StatusProbe::for_read(GuestQuery::Tools).is_err());
        for probe in [
            StatusProbe::Version,
            StatusProbe::Daemon,
            StatusProbe::Marker,
            StatusProbe::FailedProducer,
        ] {
            let command = probe.command([1; 32]);
            assert!(command.contains("set -o pipefail"));
            assert!(command.contains("exec 2>/dev/null"));
            assert!(command.contains("sha256sum --check --status"));
            assert!(command.contains(&"01".repeat(32)));
            assert!(
                !command.contains("$HOME")
                    && !command.contains("daemon status")
                    && !command.contains("sudo")
            );
        }
        let failure = StatusProbe::FailedProducer.command([1; 32]);
        assert!(failure.contains("; false; } |"));
    }
}

#[cfg(test)]
mod readiness_tests {
    use super::super::guest_status::{self, GuestRead, ProbeReply, SyntheticGuestRead};
    use super::*;
    struct Reader {
        failed_ok: bool,
        failed_bytes: Vec<u8>,
        queries: usize,
    }
    impl GuestRead for Reader {
        fn read(&mut self, query: GuestQuery) -> Result<ProbeReply> {
            self.queries += 1;
            let data=match query{
                GuestQuery::PaseoVersion=>b"0.22.3\n".to_vec(),
                GuestQuery::PaseoDaemon=>b"{\"localDaemon\":\"running\",\"connectedDaemon\":\"reachable\",\"listen\":\"127.0.0.1:6767\",\"workerPid\":42}".to_vec(),
                GuestQuery::PaseoMarker=>format!("42 lyra-guest-{}.mjs\n",crate::hex(&MODULE_DIGEST)).into_bytes(),
                _=>panic!("only synthetic fixed queries")
            };
            ProbeReply::checked(true, data)
        }
    }
    impl SyntheticGuestRead for Reader {
        fn failed_producer(&mut self) -> Result<ProbeReply> {
            ProbeReply::checked(self.failed_ok, self.failed_bytes.clone())
        }
    }
    #[test]
    fn exact_failed_producer_required_before_positive_observation() {
        let payload=b"{\"localDaemon\":\"running\",\"connectedDaemon\":\"reachable\",\"listen\":\"127.0.0.1:6767\",\"workerPid\":42}".to_vec();
        let mut reader = Reader {
            failed_ok: false,
            failed_bytes: payload.clone(),
            queries: 0,
        };
        let result = guest_status::synthetic_fixture_ready(&mut reader, "lyra-qemu-test").unwrap();
        assert_eq!(result["synthetic_fixture"], true);
        assert_eq!(result["guest_policy"], true);
        assert_eq!(reader.queries, 3);
        for (ok, raw) in [(true, payload), (false, b"{}".to_vec())] {
            let mut reader = Reader {
                failed_ok: ok,
                failed_bytes: raw,
                queries: 0,
            };
            assert!(guest_status::synthetic_fixture_ready(&mut reader, "lyra-qemu-test").is_err());
            assert_eq!(reader.queries, 0);
        }
    }
}
