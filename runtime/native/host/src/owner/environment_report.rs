//! Owner-visible technical diagnostic report. Scores measure completed checks,
//! never account trust, provider enforcement, device identity or eligibility.
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const CATEGORIES: [&str; 5] = ["proxy", "external_ip", "network", "isolation", "environment"];
const STATUSES: [&str; 5] = ["pass", "warn", "fail", "unknown", "na"];
const SOURCES: [&str; 3] = ["guest", "runtime", "external"];

pub(super) fn row(
    id: &str,
    category: &str,
    label: &str,
    status: &str,
    value: &str,
    detail: &str,
    source: &str,
) -> Value {
    json!({"id":id,"category":category,"label":label,"status":status,"value":value,"detail":detail,"source":source})
}

#[derive(Default)]
struct Counts {
    checked: u32,
    total: u32,
    points: u32,
}
impl Counts {
    fn add(&mut self, status: &str) {
        if status != "na" { self.total += 1; }
        match status {
            "pass" => { self.checked += 1; self.points += 100; }
            "warn" => { self.checked += 1; self.points += 50; }
            "fail" => self.checked += 1,
            _ => {}
        }
    }
    fn score(&self) -> Option<u32> {
        (self.checked != 0).then(|| (self.points + self.checked / 2) / self.checked)
    }
}
fn text(v: &Value, key: &str, max: usize) -> Result<()> {
    let v = v[key].as_str().ok_or(Error::Invalid)?;
    if v.chars().count() > max || v.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid);
    }
    Ok(())
}
pub(super) fn report(mode: &str, checks: Vec<Value>) -> Result<Value> {
    if !matches!(mode, "offline" | "proxy") || checks.is_empty() || checks.len() > 96 {
        return Err(Error::Invalid);
    }
    let mut ids = BTreeSet::new();
    let mut total = Counts::default();
    let mut per: [Counts; 5] = std::array::from_fn(|_| Counts::default());
    for r in &checks {
        if !r.as_object().is_some_and(|o| o.len() == 7 &&
            ["id","category","label","status","value","detail","source"].iter().all(|k|o.contains_key(*k))) {
            return Err(Error::Invalid);
        }
        let id = r["id"].as_str().ok_or(Error::Invalid)?;
        if id.is_empty() || id.len() > 64 ||
            !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b,b'_'|b'-')) ||
            !ids.insert(id) {
            return Err(Error::Invalid);
        }
        let category = r["category"].as_str().ok_or(Error::Invalid)?;
        let idx = CATEGORIES.iter().position(|v| *v == category).ok_or(Error::Invalid)?;
        let status = r["status"].as_str().filter(|v| STATUSES.contains(v)).ok_or(Error::Invalid)?;
        if !r["source"].as_str().is_some_and(|v| SOURCES.contains(&v)) {
            return Err(Error::Invalid);
        }
        text(r, "label", 120)?;
        text(r, "value", 240)?;
        text(r, "detail", 640)?;
        per[idx].add(status);
        total.add(status);
    }
    let categories = CATEGORIES.iter().zip(per).map(|(id,c)|
        json!({"id":id,"score":c.score(),"checked":c.checked,"total":c.total})
    ).collect::<Vec<_>>();
    Ok(json!({
        "version":1,"mode":mode,"checks":checks,"score":total.score(),
        "coverage":{"checked":total.checked,"total":total.total},
        "categories":categories
    }))
}
/// Source data is not used by Counts. Validate it as a separate projection
/// and verify the address-family assertion against actually observed checks.
pub(super) fn full_report(mode: &str, checks: Vec<Value>, ipnet: Value, ipv6: &str) -> Result<Value> {
    let mut technical=report(mode, checks)?;
    if !ipnet.as_object().is_some_and(|o|o.len()==3 && ["score","family","checks"].iter().all(|k|o.contains_key(*k))) {
        return Err(Error::Invalid);
    }
    let observed=|id:&str|technical["checks"].as_array().is_some_and(|rows|rows.iter().any(|r|r["id"]==id && r["status"]=="pass"));
    let skipped=|id:&str|technical["checks"].as_array().is_some_and(|rows|rows.iter().any(|r|r["id"]==id && r["status"]=="na"));
    match ipv6 {
        "observed" if mode=="proxy" && observed("external_ipv6") => {},
        "not_observed" if mode=="proxy" && observed("external_ipv4") && skipped("external_ipv6") => {},
        "not_checked" if !observed("external_ipv6") && !observed("external_ipv4") => {},
        _ => return Err(Error::Invalid),
    }
    let source=ipnet["checks"].as_array().ok_or(Error::Invalid)?;
    if source.len()>2 || source.iter().any(|r|r["category"]!="external_ip" || r["source"]!="external" || !matches!(r["id"].as_str(),Some("ipnet_ipv4"|"ipnet_ipv6"))) {
        return Err(Error::Invalid);
    }
    if !source.is_empty() { report(mode,source.clone())?; }
    if mode=="offline" && source.iter().any(|r|r["status"]!="na") { return Err(Error::Invalid); }
    match (ipnet["score"].as_u64(),ipnet["family"].as_str()) {
        (None,None) if ipnet["score"].is_null() && ipnet["family"].is_null() => {},
        (Some(n),Some(family)) if n<=100 && mode=="proxy" => {
            let (external,id)=match family {"IPv4"=>("external_ipv4","ipnet_ipv4"),"IPv6"=>("external_ipv6","ipnet_ipv6"),_=>return Err(Error::Invalid)};
            if !observed(external) || !source.iter().any(|r|r["id"]==id && r["status"]=="pass") { return Err(Error::Invalid); }
        },
        _=>return Err(Error::Invalid),
    }
    technical["ipv6"]=json!(ipv6);
    technical["ipnet"]=ipnet;
    Ok(technical)
}
pub(super) fn no_ssh_rows(proxy: bool, reason: &str) -> Vec<Value> {
    let status = if proxy {"unknown"} else {"na"};
    vec![
        row("guest_network_unavailable","network","Сеть внутри VM","unknown","Не проверено",reason,"runtime"),
        row("guest_isolation_unavailable","isolation","Маршруты внутри VM","unknown","Не проверено",reason,"runtime"),
        row("guest_isolation_probe","isolation","Активная локальная проверка изоляции","unknown","Не проверено",reason,"runtime"),
        row("guest_environment_unavailable","environment","Окружение внутри VM","unknown","Не проверено",reason,"runtime"),
        row("guest_proxy_unavailable","proxy","Запрос через прокси",status,if proxy {"Не проверено"} else {"Без интернета"},reason,"runtime"),
        row("guest_external_ip_unavailable","external_ip","Внешний IP",status,if proxy {"Не проверено"} else {"Без интернета"},reason,"runtime"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(id: &str, category: &str, status: &str) -> Value {
        row(id,category,"Проверка",status,"Значение","Доказательство","guest")
    }
    #[test]
    fn score_and_coverage_are_separate_and_na_excluded() {
        let v = report("proxy", vec![r("a","proxy","pass"),r("b","proxy","warn"),r("c","proxy","unknown"),
            r("d","isolation","fail"),r("e","environment","na")]).unwrap();
        assert_eq!(v["score"],50);
        assert_eq!(v["coverage"],json!({"checked":3,"total":4}));
        assert_eq!(v["categories"][0],json!({"id":"proxy","score":75,"checked":2,"total":3}));
        assert_eq!(v["categories"][3],json!({"id":"isolation","score":0,"checked":1,"total":1}));
        assert_eq!(v["categories"][4],json!({"id":"environment","score":null,"checked":0,"total":0}));
    }
    #[test]
    fn missing_checks_never_become_success_or_score() {
        let v=report("offline",no_ssh_rows(false,"SSH ещё не готов")).unwrap();
        assert!(v["score"].is_null());
        assert_eq!(v["coverage"],json!({"checked":0,"total":4}));
        assert_eq!(v["checks"].as_array().unwrap().iter().find(|r|r["id"]=="guest_isolation_probe").unwrap()["status"],"unknown");
    }
    #[test]
    fn source_score_is_independent_and_ipv6_absence_is_neutral() {
        let checks=vec![r("external_ipv4","external_ip","pass"),r("external_ipv6","external_ip","na"),r("isol","isolation","warn")];
        let evidence=row("ipnet_ipv4","external_ip","ipnet.coffee","pass","Metadata","Source","external");
        let src=json!({"score":23,"family":"IPv4","checks":[evidence]});
        let v=full_report("proxy",checks.clone(),src.clone(),"not_observed").unwrap();
        assert_eq!(v["score"],75); assert_eq!(v["coverage"],json!({"checked":2,"total":2}));
        assert_eq!(v["ipv6"],"not_observed"); assert_eq!(v["ipnet"]["score"],23);
        assert!(full_report("proxy",checks.clone(),src.clone(),"observed").is_err());
        let mut bad=src.clone();bad["score"]=json!(101);assert!(full_report("proxy",checks.clone(),bad,"not_observed").is_err());
        let mut bad=src;bad["family"]=json!("IPv6");assert!(full_report("proxy",checks,bad,"not_observed").is_err());
    }
    #[test]
    fn malformed_duplicate_and_untrusted_controls_rejected() {
        assert!(report("proxy",vec![r("same","proxy","pass"),r("same","network","pass")]).is_err());
        assert!(report("offline",vec![r("bad","trust_score","pass")]).is_err());
        assert!(report("offline",vec![r("bad","proxy","ok")]).is_err());
        let mut v=r("bad","proxy","pass");v["value"]=json!("\u{001b}[2J");
        assert!(report("offline",vec![v]).is_err());
        let mut v=r("bad","proxy","pass");v["authorization"]=json!("secret");
        assert!(report("offline",vec![v]).is_err());
    }
}
