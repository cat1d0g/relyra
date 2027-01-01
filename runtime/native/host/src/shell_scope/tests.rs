use super::*;
const BASE: &str = "/home/ubuntu/projects/fixture";
fn receipt() -> Value {
    json!({"ok":true,"serverId":"host-a","agent":"parent","cwd":format!("{BASE}/src")})
}
fn mount() -> Value {
    json!({"vm":"lyra-qemu-test","projectKey":"a".repeat(16),"logicalKey":"a".repeat(16),"projectPath":BASE,"boot":"a".repeat(32),"revision":"b".repeat(64),"checkout":[24,11],"logical":[24,11]})
}
fn origin() -> Value {
    json!({"serverId":"host-a","actorCwd":format!("{BASE}/src"),"mount":mount()})
}
fn header() -> Value {
    json!({"op":"shell-scope","id":1,"schema":1,"parent":"parent","cwd":"src/test","before":mount(),"after":mount(),"check":{"phase":"prepare"}})
}
fn call(h: &Value, r: &Value) -> Result<Value> {
    let (outer, raw) = validate(h, &serde_json::to_vec(r).unwrap())?;
    assert_eq!(outer, json!({"ok":true}));
    Ok(serde_json::from_slice(&raw).unwrap())
}
#[test]
fn narrow_read_only_result_for_both_phases() {
    let mut h = header();
    let expected = json!({"schema":1,"serverId":"host-a","actorCwd":format!("{BASE}/src")});
    assert_eq!(call(&h, &receipt()).unwrap(), expected);
    h["check"] = json!({"phase":"confirm","origin":origin()});
    assert_eq!(call(&h, &receipt()).unwrap(), expected);
}
#[test]
fn rejects_metadata_with_any_unknown_authority_or_option() {
    for phase in ["prepare", "confirm"] {
        let mut h = header();
        if phase == "confirm" {
            h["check"] = json!({"phase":phase,"origin":origin()});
        }
        for pointer in if phase == "prepare" {
            vec!["", "/before", "/after", "/check"]
        } else {
            vec![
                "",
                "/before",
                "/after",
                "/check",
                "/check/origin",
                "/check/origin/mount",
            ]
        } {
            for extra in ["allow", "command", "stdout", "ticket", "scope"] {
                let mut bad = h.clone();
                bad.pointer_mut(pointer).unwrap()[extra] = json!("should-not-be-here");
                assert!(
                    call(&bad, &receipt()).is_err(),
                    "accepted {pointer}/{extra}"
                );
            }
        }
        for extra in ["command", "ticket", "scope", "stdout", "allow"] {
            let mut r = receipt();
            r[extra] = json!("extra");
            assert!(call(&h, &r).is_err());
        }
    }
    for (field, val) in [
        ("op", json!("shell")),
        ("id", json!(0)),
        ("schema", json!(0)),
        ("schema", json!(1.0)),
        ("parent", json!("bad parent")),
        ("check", json!({"phase":"confirm"})),
        ("check", json!({"phase":"prepare","origin":origin()})),
    ] {
        let mut h = header();
        h[field] = val;
        assert!(call(&h, &receipt()).is_err(), "{field}");
    }
}
#[test]
fn mount_receipt_and_actor_drift_fail_even_after_an_owner_claim() {
    let invalid = [
        ("vm", json!("lyra-qemu-TEST")),
        ("projectKey", json!("f")),
        ("logicalKey", json!("F".repeat(16))),
        ("projectPath", json!(format!("{BASE}/subdir"))),
        ("boot", json!("A".repeat(32))),
        ("revision", json!("not-a-stamp")),
        ("checkout", json!([1])),
        ("logical", json!([-1, 11])),
    ];
    for (k, v) in invalid {
        let mut h = header();
        h["before"][k] = v.clone();
        h["after"][k] = v;
        assert!(call(&h, &receipt()).is_err(), "{k}");
    }
    for (k, v) in [
        ("vm", json!("lyra-qemu-next")),
        ("projectKey", json!("c".repeat(16))),
        ("logicalKey", json!("d".repeat(16))),
        ("projectPath", json!("/home/ubuntu/projects/next")),
        ("boot", json!("c".repeat(32))),
        ("revision", json!("c".repeat(64))),
        ("checkout", json!([24, 12])),
        ("logical", json!([24, 12])),
    ] {
        let mut h = header();
        h["after"][k] = v.clone();
        assert!(call(&h, &receipt()).is_err());
        h["before"][k] = v;
        h["check"] = json!({"phase":"confirm","origin":origin()});
        assert!(call(&h, &receipt()).is_err());
    }
    let mut h = header();
    h["check"] = json!({"phase":"confirm","origin":origin()});
    for (k, v) in [
        ("agent", json!("child")),
        ("serverId", json!("host-b")),
        ("cwd", json!(BASE)),
        ("ok", json!(false)),
    ] {
        let mut r = receipt();
        r[k] = v;
        assert!(call(&h, &r).is_err(), "{k}");
    }
}
#[test]
fn paths_are_canonical_and_segment_aware() {
    for (cwd, ok) in [
        ("src", true),
        ("src/./x", true),
        ("src//x", true),
        ("srcx", false),
        ("../src", false),
        ("src/../other", false),
        ("/src", false),
        ("src/\0bad", false),
    ] {
        let mut h = header();
        h["cwd"] = json!(cwd);
        assert_eq!(call(&h, &receipt()).is_ok(), ok, "{cwd}");
    }
    for (suffix, ok) in [
        ("", true),
        ("/src", true),
        ("/src/", false),
        ("/src/../other", false),
        ("2", false),
        ("/src\\other", false),
        ("//src", false),
        ("/SRC", false),
    ] {
        let mut r = receipt();
        r["cwd"] = json!(format!("{BASE}{suffix}"));
        assert_eq!(call(&header(), &r).is_ok(), ok, "{suffix}");
    }
    let mut h = header();
    h["cwd"] = json!("я".repeat(1025));
    assert!(call(&h, &receipt()).is_err());
}
#[test]
fn raw_completed_sdk_body_is_bounded_strict_json() {
    let good = serde_json::to_vec(&receipt()).unwrap();
    let duplicate = String::from_utf8(good.clone())
        .unwrap()
        .replace("\"ok\":true", "\"ok\":true,\"ok\":true");
    for bad in [
        vec![],
        vec![b' '; 8193],
        vec![0xff],
        good[..good.len() - 1].to_vec(),
        duplicate.into_bytes(),
        b"{}{}".to_vec(),
        br#"{"ok":true,"serverId":"x","agent":"parent"}"#.to_vec(),
    ] {
        assert!(validate(&header(), &bad).is_err());
    }
}
