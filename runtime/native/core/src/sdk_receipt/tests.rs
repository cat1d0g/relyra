use super::*;
const ROUTE: [&str; 4] = ["parent", "source", "target", "child"];
const CREATE: [&str; 4] = ["parent", "", "target", ""];
fn raw(body: &str) -> Vec<u8> {
    format!("{{\"ok\":true,\"sourceServerId\":\"source\",\"targetServerId\":\"target\",\"childId\":\"child\",{body}}}").into_bytes()
}
#[test]
fn exact_positive_and_report() {
    for state in [
        "starting",
        "running",
        "initializing",
        "permission",
        "timeout",
        "unknown",
        "completed",
        "error",
        "closed",
        "archived",
        "cancelled",
        "failed",
    ] {
        assert!(project(
            Kind::Status,
            0,
            &raw(&format!("\"status\":\"{state}\"")),
            ROUTE
        )
        .is_ok());
    }
    assert!(project(
        Kind::Status,
        0,
        &raw("\"status\":\"idle\",\"summary\":\"\\ud83d\\ude00 done\""),
        ROUTE
    )
    .is_ok());
    assert!(project(Kind::Status, 0, &raw("\"status\":\"idle\""), ROUTE).is_err());
    assert!(project(
        Kind::Status,
        0,
        &raw("\"status\":\"running\",\"summary\":\"done\""),
        ROUTE
    )
    .is_err());
}
#[test]
fn exact_effect_shapes_and_sticky_negative() {
    assert!(project(Kind::Create, 0, &raw("\"status\":\"starting\""), CREATE).is_ok());
    assert!(project(Kind::Create, 0, &raw("\"status\":\"running\""), CREATE).is_err());
    assert_eq!(
        project(
            Kind::Create,
            1,
            br#"{"ok":false,"disposition":"not_submitted"}"#,
            CREATE
        ),
        Ok(Receipt::NotSubmitted)
    );
    for (exit, raw) in [
        (
            0,
            br#"{"ok":false,"disposition":"not_submitted"}"#.as_slice(),
        ),
        (
            1,
            br#"{"ok":false,"disposition":"not_submitted","extra":true}"#.as_slice(),
        ),
        (
            1,
            br#"{"ok":false,"ok":false,"disposition":"not_submitted"}"#.as_slice(),
        ),
    ] {
        assert!(project(Kind::Create, exit, raw, CREATE).is_err());
    }
    assert!(project(Kind::Cancel, 0, &raw("\"status\":\"archived\""), ROUTE).is_ok());
    assert!(project(
        Kind::Cancel,
        0,
        &raw("\"status\":\"idle\",\"summary\":\"done\""),
        ROUTE
    )
    .is_err());
    assert!(project(
        Kind::Notify,
        0,
        &raw("\"status\":\"idle\",\"notified\":true"),
        ROUTE
    )
    .is_ok());
    assert!(project(
        Kind::Notify,
        0,
        &raw("\"status\":\"idle\",\"notified\":false,\"deferred\":true,\"summary\":\"done\""),
        ROUTE
    )
    .is_ok());
    assert!(project(
        Kind::Notify,
        0,
        &raw("\"status\":\"idle\",\"notified\":false,\"deferred\":true"),
        ROUTE
    )
    .is_err());
    assert!(project(
        Kind::Notify,
        0,
        &raw("\"status\":\"closed\",\"notified\":true,\"deferred\":true"),
        ROUTE
    )
    .is_err());
}
#[test]
fn malformed_utf8_escape_duplicate_and_route_denied() {
    for raw in [
        br#"{"ok":true,"o\u006b":false}"#.as_slice(),
        br#"{"x":"\ud800"}"#,
        br#"{"x":"\udc00"}"#,
        br#"{"x":"\ud800\u0000"}"#,
        br#"{"x":false,}"#,
        br#"{"x":true} trailing"#,
        br#"{"x":1}"#,
        br#"{"x":[]}"#,
        &[b'{', 0xff, b'}'],
    ] {
        assert!(parse(raw).is_err());
    }
    let r = raw("\"status\":\"idle\",\"summary\":\"done\"");
    assert!(project(Kind::Status, 0, &r, ["parent", "source", "wrong", "child"]).is_err());
    assert!(project(Kind::Status, 0, &r, ["child", "source", "target", "child"]).is_err());
    assert!(project(Kind::Status, 0, &r, ["parent", "", "target", "child"]).is_err());
    assert!(project(
        Kind::Status,
        0,
        &raw("\"status\":\"idle\",\"summary\":\"\\r\""),
        ROUTE
    )
    .is_err());
    assert!(project(
        Kind::Status,
        0,
        &raw(&format!(
            "\"status\":\"idle\",\"summary\":\"{}\"",
            "😀".repeat(1501)
        )),
        ROUTE
    )
    .is_err());
}
#[test]
fn ffi_invalid_or_short_output_not_modified() {
    let r = raw("\"status\":\"closed\"");
    let mut route = vec![];
    for s in ROUTE {
        pack(&mut route, s).unwrap();
    }
    let mut out = [0x55; 2];
    assert_eq!(
        unsafe {
            lyra_sdk_receipt(
                1,
                0,
                r.as_ptr(),
                r.len(),
                route.as_ptr(),
                route.len(),
                out.as_mut_ptr(),
                out.len(),
            )
        },
        DENY
    );
    assert_eq!(out, [0x55; 2]);
    assert_eq!(
        unsafe {
            lyra_sdk_receipt(
                99,
                0,
                r.as_ptr(),
                r.len(),
                route.as_ptr(),
                route.len(),
                out.as_mut_ptr(),
                out.len(),
            )
        },
        DENY
    );
    assert_eq!(out, [0x55; 2]);
}
