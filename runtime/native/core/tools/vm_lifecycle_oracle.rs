//! Standalone parity harness, never packaged or exposed to the guest.
#![allow(dead_code)]
#[path = "../src/vm_lifecycle.rs"]
mod vm_lifecycle;
use std::io::{self, BufRead};
use vm_lifecycle::*;

fn devs(s: &str) -> Vec<Device> {
    s.bytes()
        .map(|b| match b {
            b's' => Device::Ssh,
            b'b' => Device::Bridge,
            b'r' => Device::Region,
            _ => panic!(),
        })
        .collect()
}
fn names(d: &[Device]) -> String {
    d.iter()
        .map(|d| match d {
            Device::Ssh => 's',
            Device::Bridge => 'b',
            Device::Region => 'r',
        })
        .collect()
}
fn bit(s: &str) -> bool {
    s == "1"
}
fn output(s: &str) {
    for b in s.bytes() {
        print!("{b:02x}");
    }
    println!();
}
fn status(s: &str) -> RegionStatus {
    match s {
        "pending" => RegionStatus::Pending,
        "ready" => RegionStatus::Ready,
        "missing" => RegionStatus::Missing,
        "installing" => RegionStatus::Installing,
        "failed" => RegionStatus::Failed,
        "error" => RegionStatus::Error,
        _ => panic!(),
    }
}
fn outcome(s: &str) -> RegionOutcome {
    match s {
        "ready" => RegionOutcome::Ready,
        "missing" => RegionOutcome::Missing,
        "installing" => RegionOutcome::Installing,
        "error" => RegionOutcome::Error,
        _ => panic!(),
    }
}

const TOKEN: &str = "0123456789abcdef";
const KEY: &str = "ssh-ed25519 QUJDRA==";
fn data<'a>(region: &'a str, online: bool) -> TrustedPayloads<'a> {
    TrustedPayloads {
        mount_token: Some(TOKEN),
        relay: Some(MountAsset {
            encoded: "H4sIAAAAAAAC/ytKzUms1E3LrCgpLUoFAH1iPKcNAAAA",
            sha256: "901b67ae56ddb5830abb3b32771b5371cd34c419c820e80e4237e2cd80b795e7",
        }),
        mount_service: Some(MountAsset {
            encoded: "c2VydmljZS1maXh0dXJlCg==",
            sha256: "2b4c8dc2f4d72d7b4c48f1a771c4fa13151d80d1f17805d7f84f3e829766db2a",
        }),
        ssh_public: Some(KEY),
        region: Some(region),
        region_online: online,
    }
}
struct Fixture {
    trace: Vec<String>,
    status: RegionOutcome,
    selected: &'static str,
    fail_at: Option<usize>,
}
impl Fixture {
    fn step(&mut self, s: String) -> Result<(), ()> {
        self.trace.push(s);
        if self.fail_at == Some(self.trace.len()) {
            Err(())
        } else {
            Ok(())
        }
    }
}
impl BootstrapIo for Fixture {
    type Error = ();
    fn wait_prompt(&mut self, t: u32) -> Result<(), ()> {
        self.step(format!("prompt:{t}"))
    }
    fn transfer(&mut self, _: &BootstrapPlan) -> Result<u64, ()> {
        self.step("transfer".into())?;
        Ok(777)
    }
    fn wait_devices(&mut self, a: u64, t: u32) -> Result<(), ()> {
        self.step(format!("devices:{a}:{t}"))
    }
    fn wait_region(&mut self, a: u64, t: u32) -> Result<RegionOutcome, ()> {
        self.step(format!("region:{a}:{t}"))?;
        Ok(self.status)
    }
    fn record_region(&mut self, r: RegionOutcome, t: Option<u32>) -> Result<(), ()> {
        self.step(format!("record:{r:?}:{}", t.unwrap_or(0)).to_lowercase())
    }
    fn export_locale(&mut self, b: bool) -> Result<(), ()> {
        self.step(format!("export:{}", if b { self.selected } else { "C" }))
    }
    fn wait_mount(&mut self, a: u64, k: &str, t: u32) -> Result<(), ()> {
        self.step(format!("mount:{a}:{k}:{t}"))
    }
    fn commit_mount(&mut self) -> Result<(), ()> {
        self.step("commit-mount".into())
    }
    fn wait_forward(&mut self, a: u64, t: u32) -> Result<(), ()> {
        self.step(format!("forward:{a}:{t}"))
    }
    fn commit_forward(&mut self) -> Result<(), ()> {
        self.step("commit-forward".into())
    }
    fn wait_ssh_pin(&mut self, a: u64, t: u32) -> Result<String, ()> {
        self.step(format!("pin:{a}:{t}"))?;
        Ok(KEY.into())
    }
    fn pin_ssh(&mut self, k: &str) -> Result<(), ()> {
        assert_eq!(k, KEY);
        self.step("pin-key".into())
    }
    fn verify_ssh(&mut self) -> Result<(), ()> {
        self.step("verify-ssh".into())
    }
    fn remove_ssh_marker(&mut self) -> Result<(), ()> {
        self.step("remove-ssh".into())
    }
    fn clear_pending(&mut self, d: &[Device]) -> Result<(), ()> {
        self.step(format!("clear:{}", names(d)))
    }
}
fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let a: Vec<_> = line.split('\t').collect();
        match a[0] {
            "region" => output(&region_script(a[1], bit(a[2])).unwrap()),
            "hardware" => {
                let update = HardwareUpdate {
                    region_changed: bit(a[2]),
                    ssh: bit(a[3]),
                    has_keys: bit(a[4]),
                    bridge: bit(a[6]),
                    was_bridge: bit(a[7]),
                };
                let mut prepared = false;
                let mut pending = String::new();
                let reset = update
                    .apply(
                        &devs(a[1]),
                        || Ok::<_, ()>(()),
                        || {
                            prepared = true;
                            Ok(())
                        },
                        || Ok(bit(a[5])),
                        |devices| {
                            pending = names(&devices);
                            Ok(())
                        },
                    )
                    .unwrap();
                output(&format!("{pending}:{}:{}", u8::from(prepared), u8::from(reset)));
            }
            "poll" => {
                let evidence = match a[4] {
                    "none" => LocaleEvidence::None,
                    "ready" => LocaleEvidence::Ready,
                    "failed" => LocaleEvidence::Failed,
                    _ => panic!(),
                };
                let mut committed = false;
                let result = region_poll(
                    bit(a[1]),
                    bit(a[2]),
                    status(a[3]),
                    || Ok::<_, ()>(evidence),
                    || Ok(bit(a[5])),
                    || {
                        committed = true;
                        Ok(true)
                    },
                    |_| Ok(()),
                )
                .unwrap();
                if committed {
                    output("commit");
                } else {
                    output(&format!("{result:?}").to_lowercase());
                }
            }
            "bootstrap" => {
                let p = BootstrapPlan::new(
                    &devs(a[1]),
                    bit(a[2]),
                    bit(a[3]),
                    bit(a[4]).then_some("v"),
                    bit(a[5]).then_some("v"),
                    bit(a[6]).then_some(FORWARD_VERSION),
                );
                let text = render(&p, &data("berlin", bit(a[7]))).unwrap();
                let mut f = Fixture {
                    trace: vec![],
                    status: outcome(a[8]),
                    selected: "de_DE",
                    fail_at: None,
                };
                execute(
                    &p,
                    &["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"],
                    &mut f,
                )
                .unwrap();
                output(&format!("{text}\0{}", f.trace.join("\n")));
            }
            _ => panic!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_effect_stops_at_exact_boundary() {
        let p = BootstrapPlan::new(
            &[Device::Ssh, Device::Bridge, Device::Region],
            true,
            true,
            Some("v"),
            None,
            None,
        );
        let fixture = || Fixture {
            trace: vec![],
            status: RegionOutcome::Ready,
            selected: "de_DE",
            fail_at: None,
        };
        let mut all = fixture();
        execute(
            &p,
            &["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"],
            &mut all,
        )
        .unwrap();
        for i in 1..=all.trace.len() {
            let mut f = fixture();
            f.fail_at = Some(i);
            assert_eq!(
                execute(
                    &p,
                    &["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc"],
                    &mut f
                ),
                Err(())
            );
            assert_eq!(f.trace, &all.trace[..i]);
        }
    }
    #[test]
    fn no_arbitrary_shell_fields() {
        let p = BootstrapPlan::new(
            &[Device::Ssh, Device::Region],
            true,
            false,
            Some("v"),
            None,
            None,
        );
        let mut d = data("berlin", false);
        d.mount_token = Some("';echo bad");
        assert!(render(&p, &d).is_err());
        d.mount_token = Some(TOKEN);
        d.ssh_public = Some("ssh-ed25519 x;false");
        assert!(render(&p, &d).is_err());
        d.ssh_public = Some(KEY);
        d.region = Some("berlin;false");
        assert!(render(&p, &d).is_err());
        d.region = Some("berlin");
        d.relay.as_mut().unwrap().encoded = "x;false";
        assert!(render(&p, &d).is_err());
    }
    #[test]
    fn duplicated_legacy_pending_is_not_silently_normalized() {
        let p = BootstrapPlan::new(
            &[Device::Ssh, Device::Ssh, Device::Region, Device::Region],
            true,
            true,
            None,
            None,
            Some(FORWARD_VERSION),
        );
        let mut f = Fixture {
            trace: vec![],
            status: RegionOutcome::Missing,
            selected: "de_DE",
            fail_at: None,
        };
        execute(&p, &[], &mut f).unwrap();
        assert_eq!(f.trace.last().unwrap(), "clear:ssr");
        assert_eq!(
            remove_completed(&[Device::Ssh, Device::Bridge, Device::Ssh], &[Device::Ssh]),
            vec![Device::Bridge]
        );
    }
}
