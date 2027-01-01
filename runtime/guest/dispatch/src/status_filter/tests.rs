use super::*;
const VALID:&[u8]=br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42}"#;
fn json(out: Vec<u8>) -> serde_json::Value {
    serde_json::from_slice(&out).unwrap()
}
fn daemon(raw: &[u8]) -> Result<serde_json::Value, FilterError> {
    filter(Mode::Daemon, raw).map(json)
}
#[test]
fn allowlist_projection_never_returns_unknown_values() {
    let broad=br#"{"providerSummary":{"private":"SYNTHETIC_HIDDEN_PATH","quota":[1,2]},"localDaemon":"running","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42,"other":{"nested":[true,3.4,null]}}"#;
    assert_eq!(
        json(filter(Mode::Daemon, broad).unwrap()),
        json(filter(Mode::Daemon, VALID).unwrap())
    );
    assert_eq!(daemon(broad).unwrap().as_object().unwrap().len(), 4);
    let raw = filter(Mode::Daemon, broad).unwrap();
    assert!(!raw.windows(b"SYNTHETIC".len()).any(|s| s == b"SYNTHETIC"));
}
#[test]
fn nonrunning_never_reports_pid_or_arbitrary_listener() {
    for raw in [
        br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":"other","workerPid":42}"#.as_slice(),
        br#"{"localDaemon":"stopped","connectedDaemon":"reachable","listen":"127.0.0.1:6767","workerPid":42}"#,
        br#"{"localDaemon":"running","connectedDaemon":true,"listen":"127.0.0.1:6767"}"#,
        br#"{"localDaemon":["running"],"connectedDaemon":"reachable","listen":"127.0.0.1:6767"}"#,
        br#"{"localDaemon":"running","connectedDaemon":"reachable","listen":null}"#,
    ]{assert_eq!(daemon(raw).unwrap(),serde_json::json!({}));}
}
#[test]
fn exact_integer_pid_never_coerces_bool_float_strings_or_large_values() {
    let text = std::str::from_utf8(VALID).unwrap();
    for invalid in [
        "true",
        "\"42\"",
        "42.0",
        "4.2e1",
        "-1",
        "0",
        "18446744073709551616",
        "null",
        "{\"$serde_json::private::Number\":\"42\"}",
    ] {
        let raw = text.replace("42", invalid);
        let value = daemon(raw.as_bytes()).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 3, "{invalid}");
    }
    for pid in ["1", "42", "18446744073709551615"] {
        let raw = text.replace("42", pid);
        assert_eq!(
            daemon(raw.as_bytes()).unwrap()["workerPid"].as_u64(),
            pid.parse::<u64>().ok()
        );
    }
}
#[test]
fn duplicate_malformed_nonobject_trailing_bounded_fail_closed() {
    for raw in [
        br#"{"localDaemon":"stopped","localDaemon":"running"}"#.as_slice(),
        br#"{"localDaemon":"stopped","\u006cocalDaemon":"running"}"#,
        br#"{"workerPid":1,"workerPid":2}"#,
        br#"{"unknown":{"nested":1,"nested":2}}"#,
        br#"{"unknown":[{"a":1,"a":2}]}"#,
        br#"{"unknown":1,"unknown":2}"#,
        br#"{"unknown":1}{}"#,
        br#"[]"#,
        br#""running""#,
        br#"{"other":"bad\uD800"}"#,
        b"\xff",
        b"",
    ] {
        assert_eq!(daemon(raw), Err(FilterError::Malformed));
    }
    let mut exactly = VALID.to_vec();
    exactly.resize(STATUS_LIMIT, b' ');
    assert!(daemon(&exactly).is_ok());
    exactly.push(b' ');
    assert_eq!(daemon(&exactly), Err(FilterError::Oversize));
    let mut bom = b"\xef\xbb\xbf".to_vec();
    bom.extend_from_slice(VALID);
    assert_eq!(daemon(&bom), daemon(VALID));
    let deep = format!("{{\"unknown\":{}0{}}}", "[".repeat(150), "]".repeat(150));
    assert_eq!(daemon(deep.as_bytes()), Err(FilterError::Malformed));
}
#[test]
fn version_exact_and_marker_only_canonical_pid_module() {
    assert_eq!(filter(Mode::Version, b" 0.22.3\n").unwrap(), b"0.22.3\n");
    for raw in [
        b"0.22.4".as_slice(),
        b"0.22.3\nprivate",
        b"prefix 0.22.3",
        b"",
    ] {
        assert_eq!(filter(Mode::Version, raw), Err(FilterError::NotRecognized));
    }
    let marker = format!("42 lyra-guest-{}.mjs", "07".repeat(32));
    assert_eq!(
        filter(Mode::Marker, format!("{marker}\n\n").as_bytes()).unwrap(),
        format!("{marker}\n").as_bytes()
    );
    for wrong in [
        marker.replacen("42", "042", 1),
        marker.replacen("42", "0", 1),
        marker.replacen("42", "-42", 1),
        marker.replacen("42", "18446744073709551616", 1),
        marker.replace("07", "AF"),
        marker.replace("lyra-guest-", "other-"),
        format!("{marker}\r\n"),
        format!("{marker} "),
        format!("{marker}/path"),
    ] {
        assert_eq!(
            filter(Mode::Marker, wrong.as_bytes()),
            Err(FilterError::NotRecognized)
        );
    }
    assert_eq!(
        filter(Mode::Marker, &[b'x'; SHORT_LIMIT + 1]),
        Err(FilterError::Oversize)
    );
    assert_eq!(
        filter(Mode::Version, &[b' '; SHORT_LIMIT + 1]),
        Err(FilterError::Oversize)
    );
}
