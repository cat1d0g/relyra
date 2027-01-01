use super::*;
fn j(s: &str) -> Json {
    Json::parse(s.as_bytes()).unwrap()
}
fn ok(s: &str, x: &str) -> bool {
    validate(&j(s), &j(x)).is_ok()
}
#[test]
fn exact_integer_float_and_canonical_equality() {
    let n = Json::Int("9007199254740993".into());
    let f = Json::Float(9007199254740992.0f64.to_bits());
    assert_eq!(numeric(&n, &f).unwrap(), Ordering::Greater);
    assert_eq!(
        numeric(&Json::Int("0".into()), &Json::Float((-0.0f64).to_bits())).unwrap(),
        Ordering::Equal
    );
    assert_eq!(compare_int_float("0", f64::from_bits(1)), Ordering::Less);
    assert_eq!(
        compare_int_float("0", -f64::from_bits(1)),
        Ordering::Greater
    );
    assert_eq!(compare_int_float("-1", -1.5), Ordering::Greater);
    assert!(!ok(r#"{"const":1}"#, "1.0"));
    assert!(!ok(r#"{"const":-0.0}"#, "0.0"));
    assert!(ok(r#"{"type":"integer"}"#, "1.0"));
    assert!(!ok(r#"{"type":"integer"}"#, "1.5"));
    assert!(ok(r#"{"uniqueItems":true}"#, "[1,1.0,-0.0,0.0]"));
    assert!(!ok(r#"{"uniqueItems":true}"#, "[1,1]"));
}
#[test]
fn local_ref_and_legacy_branch_error_order() {
    assert!(ok(
        r##"{"$defs":{"a/b":{"type":"string"}},"$ref":"#/$defs/a~1b"}"##,
        r#""ok""#
    ));
    assert!(matches!(
        validate(&j(r#"{"$ref":"https://invalid.invalid"}"#), &j("null")),
        Err(Error::Project("Внешние ссылки схемы MCP запрещены"))
    ));
    let s = j(r#"{"anyOf":[true,{"pattern":"x"}]}"#);
    assert!(matches!(
        validate(&s, &j("null")),
        Err(Error::Project(UNSUPPORTED))
    ));
    assert!(ok(r#"{"minLength":1,"maxLength":1}"#, r#""😀""#));
    assert!(!ok(r#"{"minLength":1,"maxLength":1}"#, r#""é""#));
    assert!(ok(r#"{"minimum":"not checked on strings"}"#, r#""x""#));
}
#[test]
fn bounded_work_is_error_not_negatable_false() {
    let s = j(r#"{"not":{"allOf":[true,true,true]}}"#);
    let x = j("null");
    let mut validator = Validator {
        root: &s,
        remaining: 2,
        memo: HashMap::new(),
    };
    assert!(matches!(
        validator.walk(&s, &x, 0),
        Err(Error::Project(COMPLEX))
    ));
}
#[test]
fn strict_typed_rpc_no_echo() {
    let schema = br#"{"type":"object"}"#;
    let value = br#"{"x":9007199254740993}"#;
    let body = [schema.as_slice(), value.as_slice()].concat();
    let h = serde_json::json!({"op":"mcp-validate-schema","id":1,"schema_len":schema.len()});
    let (r, b) = rpc(&h, &body).unwrap();
    assert_eq!(r, serde_json::json!({"ok":true}));
    assert!(b.is_empty());
    let h = serde_json::json!({"op":"mcp-validate-schema","id":1,"schema_len":schema.len(),"tool":"ignored"});
    assert!(rpc(&h, &body).is_err());
}
