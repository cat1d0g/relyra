//! Isolated synthetic process witness for the existing native owner parser
//! and new guest-side readiness projection. Nothing registered in release;
//! the explicit test driver supplies its just-built local filter executable.
use super::{paseo_status, GuestQuery, GuestRead, ProbeReply, ReviewedModuleDigest};
use crate::error::{Error, Result};
use serde_json::json;
use std::{
    collections::VecDeque,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

struct Synthetic(VecDeque<(GuestQuery, Vec<u8>)>);
impl Synthetic {
    fn new(rows: &[(GuestQuery, &[u8])]) -> Self {
        Self(rows.iter().map(|(q, bytes)| (*q, bytes.to_vec())).collect())
    }
}
impl GuestRead for Synthetic {
    fn read(&mut self, query: GuestQuery) -> Result<ProbeReply> {
        let (expected, raw) = self.0.pop_front().expect("unexpected synthetic effect");
        assert_eq!(query, expected);
        let mode = match query {
            GuestQuery::PaseoVersion => "version",
            GuestQuery::PaseoDaemon => "daemon",
            GuestQuery::PaseoMarker => "marker",
            _ => panic!("only fixed synthetic readiness filter modes"),
        };
        let bin = PathBuf::from(
            std::env::var_os("LYRA_STATUS_FILTER_TEST_BIN")
                .expect("explicit test-built filter artifact"),
        );
        let mut child = Command::new(bin)
            .arg(mode)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let write = child.stdin.take().ok_or(Error::Invalid)?.write_all(&raw);
        let output = child.wait_with_output()?;
        write?;
        assert!(output.stderr.is_empty());
        assert!(output.stdout.len() <= 128);
        assert!(!output
            .stdout
            .windows(b"SYNTHETIC_IGNORED".len())
            .any(|s| s == b"SYNTHETIC_IGNORED"));
        ProbeReply::checked(output.status.success(), output.stdout)
    }
}
const VERSION: &[u8] = b"0.22.3\n";
const BROAD:&[u8]=br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42,"other":{"synthetic":"SYNTHETIC_IGNORED","rows":[1,2,null]}}"#;
const ALIAS: &str = "lyra-qemu-fixture";

#[test]
fn actual_filter_process_existing_native_readiness_parser_exact_positive() {
    let digest = ReviewedModuleDigest::new([7; 32]);
    let marker = format!("42 lyra-guest-{}.mjs\n", "07".repeat(32));
    let mut reader = Synthetic::new(&[
        (GuestQuery::PaseoVersion, VERSION),
        (GuestQuery::PaseoDaemon, BROAD),
        (GuestQuery::PaseoMarker, marker.as_bytes()),
    ]);
    assert_eq!(
        paseo_status(&mut reader, ALIAS, Some(digest)).unwrap(),
        json!({
            "installed":true,"version":"0.22.3","running":true,"address":"ssh://lyra-qemu-fixture","guest_policy":true
        })
    );
    assert!(reader.0.is_empty());
}
#[test]
fn actual_filter_process_never_fabricates_ready_policy_or_queries_missing() {
    let digest = ReviewedModuleDigest::new([7; 32]);
    let mut absent = Synthetic::new(&[(GuestQuery::PaseoVersion, b"other")]);
    let result = paseo_status(&mut absent, ALIAS, Some(digest)).unwrap();
    assert_eq!(result["installed"], false);
    assert_eq!(result["running"], false);
    assert!(absent.0.is_empty());
    for bad in [
        br#"{"localDaemon":"running","localDaemon":"stopped"}"#.as_slice(),
        br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"other"}"#,
    ] {
        let mut reader = Synthetic::new(&[
            (GuestQuery::PaseoVersion, VERSION),
            (GuestQuery::PaseoDaemon, bad),
        ]);
        let result = paseo_status(&mut reader, ALIAS, Some(digest)).unwrap();
        assert_eq!(result["running"], false);
        assert!(result.get("guest_policy").is_none());
        assert!(reader.0.is_empty());
    }
    let invalid_pid=br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":"42"}"#;
    let mut reader = Synthetic::new(&[
        (GuestQuery::PaseoVersion, VERSION),
        (GuestQuery::PaseoDaemon, invalid_pid),
    ]);
    let result = paseo_status(&mut reader, ALIAS, Some(digest)).unwrap();
    assert_eq!(result["running"], true);
    assert_eq!(result["guest_policy"], false);
    assert!(reader.0.is_empty());
    for marker in [
        format!("43 lyra-guest-{}.mjs", "07".repeat(32)),
        format!("42 lyra-guest-{}.mjs", "08".repeat(32)),
        String::from("SYNTHETIC_IGNORED"),
    ] {
        let mut reader = Synthetic::new(&[
            (GuestQuery::PaseoVersion, VERSION),
            (GuestQuery::PaseoDaemon, BROAD),
            (GuestQuery::PaseoMarker, marker.as_bytes()),
        ]);
        assert_eq!(
            paseo_status(&mut reader, ALIAS, Some(digest)).unwrap()["guest_policy"],
            false
        );
        assert!(reader.0.is_empty());
    }
    let mut reader = Synthetic::new(&[
        (GuestQuery::PaseoVersion, VERSION),
        (GuestQuery::PaseoDaemon, BROAD),
    ]);
    assert_eq!(
        paseo_status(&mut reader, ALIAS, None).unwrap()["guest_policy"],
        false
    );
    assert!(reader.0.is_empty());
}
