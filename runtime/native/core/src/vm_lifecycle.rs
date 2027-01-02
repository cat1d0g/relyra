//! VM provisioning decisions, separate from agent/permission policy. This
//! standalone domain service never accesses paths or executes a shell. The
//! owner supplies already validated VM state and reviewed assets, and performs
//! the typed effects. It deliberately keeps legacy ordering and duplicates in
//! pending device lists so saved historical hardware settings remain valid.
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Ssh,
    Bridge,
    Region,
}

pub const DEFAULT_MEMORY: u32 = 4096;
pub const DEFAULT_CPUS: u32 = 2;
pub const DEFAULT_REGION: &str = "utc";

#[cfg(feature = "host-share")]
pub fn default_profile() -> serde_json::Value {
    serde_json::json!({"username": "ubuntu", "hostname": "lyra.local", "tempdir": "/tmp"})
}

/// The legacy controller resolves repeated JSON keys before this check.
/// The native owner rejects duplicates in its strict decoder upstream.
pub fn hardware_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = 0u8;
    for key in keys {
        let bit = match key {
            "memory" => 1,
            "ssh" => 2,
            "bridge" => 4,
            "pending" => 8,
            "profile" => 16,
            "cpus" => 32,
            "region" => 64,
            _ => return false,
        };
        if seen & bit != 0 {
            return false;
        }
        seen |= bit;
    }
    seen & 15 == 15
}

impl Device {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "ssh" => Some(Self::Ssh),
            "bridge" => Some(Self::Bridge),
            "region" => Some(Self::Region),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Bridge => "bridge",
            Self::Region => "region",
        }
    }
}

pub fn stored_devices<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<Vec<Device>> {
    names.into_iter().map(Device::from_name).collect()
}

pub fn needs_ssh_keys(ssh: bool, has_keys: bool) -> bool {
    ssh && !has_keys
}

pub struct HardwareUpdate {
    pub region_changed: bool,
    pub ssh: bool,
    pub has_keys: bool,
    pub bridge: bool,
    pub was_bridge: bool,
}

impl HardwareUpdate {
    /// Observe the durable marker after key creation. Publishing may fail
    /// after a write, so never retry here or report a region reset early.
    pub fn apply<E>(
        &self,
        previous: &[Device],
        mark: impl FnOnce() -> Result<(), E>,
        prepare: impl FnOnce() -> Result<(), E>,
        read_marker: impl FnOnce() -> Result<bool, E>,
        publish: impl FnOnce(Vec<Device>) -> Result<(), E>,
    ) -> Result<bool, E> {
        if needs_ssh_keys(self.ssh, self.has_keys) {
            mark()?;
            prepare()?;
        }
        let bootstrap = self.ssh && read_marker()?;
        let mut pending = previous.to_vec();
        for (needed, device) in [
            (self.region_changed, Device::Region),
            (bootstrap, Device::Ssh),
            (self.bridge && !self.was_bridge, Device::Bridge),
        ] {
            if needed && !pending.contains(&device) {
                pending.push(device);
            }
        }
        publish(pending)?;
        Ok(self.region_changed)
    }
}

pub fn remove_completed(previous: &[Device], done: &[Device]) -> Vec<Device> {
    previous
        .iter()
        .copied()
        .filter(|x| !done.contains(x))
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegionOutcome {
    Ready,
    Missing,
    Installing,
    Error,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocaleEvidence {
    None,
    Ready,
    Failed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum RegionStatus {
    Pending,
    Ready,
    Missing,
    Installing,
    Failed,
    Error,
    Other,
}

/// A stopped or already settled guest needs no console or clock access.
/// Only successful persistence of the pending list can complete installation.
pub fn region_poll<E>(
    pending: bool,
    running: bool,
    status: RegionStatus,
    evidence: impl FnOnce() -> Result<LocaleEvidence, E>,
    expired: impl FnOnce() -> Result<bool, E>,
    commit: impl FnOnce() -> Result<bool, E>,
    record: impl FnOnce(RegionStatus) -> Result<(), E>,
) -> Result<RegionStatus, E> {
    if !pending {
        return Ok(RegionStatus::Ready);
    }
    if !running {
        return Ok(RegionStatus::Pending);
    }
    if status != RegionStatus::Installing {
        return Ok(status);
    }
    let result = match evidence()? {
        LocaleEvidence::Ready => {
            if commit()? {
                RegionStatus::Ready
            } else {
                RegionStatus::Error
            }
        }
        LocaleEvidence::Failed => RegionStatus::Failed,
        LocaleEvidence::None if expired()? => RegionStatus::Failed,
        LocaleEvidence::None => return Ok(RegionStatus::Installing),
    };
    record(result)?;
    Ok(result)
}

pub const FORWARD_VERSION: &str = "localhost-tcp-1";
const SSH_CONFIG_B64: &str = "UGFzc3dvcmRBdXRoZW50aWNhdGlvbiBubwpQZXJtaXRSb290TG9naW4gbm8KQWxsb3dBZ2VudEZvcndhcmRpbmcgbm8KWDExRm9yd2FyZGluZyBubwpBbGxvd1RjcEZvcndhcmRpbmcgeWVzCkdhdGV3YXlQb3J0cyBubwpQZXJtaXRMaXN0ZW4gMTI3LjAuMC4xOioK";

#[derive(Debug, Eq, PartialEq)]
pub struct BootstrapPlan {
    pub pending: Vec<Device>,
    pub upgrade_mount: bool,
    pub upgrade_forward: bool,
}
impl BootstrapPlan {
    pub fn new(
        previous: &[Device],
        ssh: bool,
        bridge: bool,
        mount_version: Option<&str>,
        mount_marker: Option<&str>,
        forward_marker: Option<&str>,
    ) -> Self {
        Self {
            pending: previous
                .iter()
                .copied()
                .filter(|x| match x {
                    Device::Ssh => ssh,
                    Device::Bridge => bridge,
                    Device::Region => true,
                })
                .collect(),
            upgrade_mount: mount_version.is_some() && mount_version != mount_marker,
            upgrade_forward: ssh && forward_marker != Some(FORWARD_VERSION),
        }
    }
    pub fn needed(&self) -> bool {
        !self.pending.is_empty() || self.upgrade_mount || self.upgrade_forward
    }
}

/// Fixed fields of the project file presentation profile. Address maps
/// are checked separately, after these three fields and in that order.
pub fn validate_identity(
    user: &str,
    host: &str,
    temp: &str,
) -> Result<(), &'static std::ffi::CStr> {
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if user == "root"
        || !(1..=32).contains(&user.len())
        || !user.as_bytes()[0].is_ascii_lowercase()
        || !user.bytes().all(|b| alnum(b) || matches!(b, b'_' | b'-'))
    {
        return Err(c"Недопустимое имя пользователя");
    }
    if host.len() > 63
        || host.split('.').any(|label| {
            label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label.bytes().all(|b| alnum(b) || b == b'-')
        })
    {
        return Err(c"Недопустимое имя компьютера");
    }
    if !matches!(temp, "/tmp" | "/var/tmp") {
        return Err(c"Недопустимая временная папка");
    }
    Ok(())
}

pub fn valid_vm_name(name: &str) -> bool {
    name.strip_prefix("lyra-qemu-").is_some_and(|s| {
        !s.is_empty()
            && s.len() <= 29
            && s.as_bytes()[0].is_ascii_alphanumeric()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

pub fn valid_disk_size(gib: u64) -> bool {
    (3..=1024).contains(&gib)
}

// The menu order is part of the controller's public catalog.
type Region = (
    &'static str, // key
    &'static str, // country
    &'static str, // city
    &'static str, // zone
    &'static str, // locale
);
const REGIONS: &[Region] = &[
    ("utc", "По умолчанию", "UTC", "Etc/UTC", "C"),
    ("berlin", "Германия", "Берлин", "Europe/Berlin", "de_DE"),
    ("frankfurt", "Германия", "Франкфурт-на-Майне", "Europe/Berlin", "de_DE"),
    ("munich", "Германия", "Мюнхен", "Europe/Berlin", "de_DE"),
    ("vienna", "Австрия", "Вена", "Europe/Vienna", "de_AT"),
    ("london", "Великобритания", "Лондон", "Europe/London", "en_GB"),
    ("madrid", "Испания", "Мадрид", "Europe/Madrid", "es_ES"),
    ("rome", "Италия", "Рим", "Europe/Rome", "it_IT"),
    ("toronto", "Канада", "Торонто", "America/Toronto", "en_CA"),
    ("vancouver", "Канада", "Ванкувер", "America/Vancouver", "en_CA"),
    ("amsterdam", "Нидерланды", "Амстердам", "Europe/Amsterdam", "nl_NL"),
    ("warsaw", "Польша", "Варшава", "Europe/Warsaw", "pl_PL"),
    ("lisbon", "Португалия", "Лиссабон", "Europe/Lisbon", "pt_PT"),
    ("moscow", "Россия", "Москва", "Europe/Moscow", "ru_RU"),
    ("singapore", "Сингапур", "Сингапур", "Asia/Singapore", "en_SG"),
    ("new-york", "США", "Нью-Йорк", "America/New_York", "en_US"),
    ("chicago", "США", "Чикаго", "America/Chicago", "en_US"),
    ("denver", "США", "Денвер", "America/Denver", "en_US"),
    ("los-angeles", "США", "Лос-Анджелес", "America/Los_Angeles", "en_US"),
    ("istanbul", "Турция", "Стамбул", "Europe/Istanbul", "tr_TR"),
    ("helsinki", "Финляндия", "Хельсинки", "Europe/Helsinki", "fi_FI"),
    ("paris", "Франция", "Париж", "Europe/Paris", "fr_FR"),
    ("prague", "Чехия", "Прага", "Europe/Prague", "cs_CZ"),
    ("zurich", "Швейцария", "Цюрих", "Europe/Zurich", "de_CH"),
    ("stockholm", "Швеция", "Стокгольм", "Europe/Stockholm", "sv_SE"),
    ("tokyo", "Япония", "Токио", "Asia/Tokyo", "ja_JP"),
];

#[cfg(feature = "host-share")]
pub fn region_catalog() -> serde_json::Value {
    let mut catalog = serde_json::Map::new();
    for &(key, country, city, zone, locale) in REGIONS {
        catalog.insert(
            key.to_owned(),
            serde_json::json!({
                "country": country, "city": city, "zone": zone, "locale": locale
            }),
        );
    }
    serde_json::Value::Object(catalog)
}

pub fn region_preset(key: &str) -> Option<(&'static str, &'static str)> {
    REGIONS
        .iter()
        .find(|row| row.0 == key)
        .map(|row| (row.3, row.4))
}

pub fn validate_resources(memory: u32, cpus: u32) -> Result<(), &'static std::ffi::CStr> {
    if !(1..=8).contains(&cpus) {
        return Err(c"Выберите от 1 до 8 виртуальных процессоров");
    }
    if !(1024..=8192).contains(&memory) || memory % 1024 != 0 {
        return Err(c"Выберите от 1 до 8 ГБ оперативной памяти с шагом 1 ГБ");
    }
    Ok(())
}

/// Render exactly one existing approved VM region preset. No caller-supplied
/// timezone, locale, script or shell fragment is accepted here.
pub fn region_script(region: &str, online: bool) -> Result<String, &'static str> {
    let (zone, locale) = region_preset(region).ok_or("invalid VM region")?;
    let apply = format!("localectl set-locale LANG={locale}.UTF-8 LC_MESSAGES=C.UTF-8");
    let generate = format!("localedef -i {locale} -f UTF-8 {locale}.UTF-8");
    let check = format!("locale -a | grep -Fxiq '{locale}.utf8'");
    let missing = if online && locale != "C" {
        let worker = format!("set -e\ntrap 'echo LYRA_LOCALES_FAILED > /dev/console' EXIT\nexport DEBIAN_FRONTEND=noninteractive\napt-get -o Acquire::Retries=1 -o Acquire::http::Timeout=30 update\napt-get -o DPkg::Lock::Timeout=90 -y --no-install-recommends install locales\n{generate}\n{check}\n{apply}\ntrap - EXIT\necho LYRA_LOCALES_APPLIED > /dev/console");
        let quoted = format!("'{}'", worker.replace('\'', "'\"'\"'"));
        format!("sudo -n systemd-run --quiet --collect --no-block --unit=lyra-locales --property=After=cloud-final.service /bin/sh -c {quoted}\necho LYRA_REGION_INSTALLING")
    } else {
        "echo LYRA_REGION_MISSING".into()
    };
    Ok(format!("set -e\nsudo -n timedatectl set-timezone {zone}\ntest \"$(timedatectl show -p Timezone --value)\" = {zone}\nif ! {check}; then\n    if ! test -r /usr/share/i18n/locales/{locale}; then\n        sudo -n localectl set-locale LANG=C.UTF-8\n        {missing}\n        exit 0\n    fi\n    sudo -n {generate}\n    {check}\nfi\nsudo -n {apply}\necho LYRA_REGION_READY"))
}

/// The backend supplies these two reviewed mount file payloads, and only the
/// validated public (not private) local SSH key. Paths/modes/commands are fixed
/// below, never caller parameters. Region input is a fixed existing preset.
pub struct MountAsset<'a> {
    pub encoded: &'a str,
    pub sha256: &'a str,
}
pub struct TrustedPayloads<'a> {
    pub mount_token: Option<&'a str>,
    pub relay: Option<MountAsset<'a>>,
    pub mount_service: Option<MountAsset<'a>>,
    pub ssh_public: Option<&'a str>,
    pub region: Option<&'a str>,
    pub region_online: bool,
}
fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn b64(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 16 * 1024 * 1024
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}
fn public_key(value: &str) -> bool {
    value
        .strip_prefix("ssh-ed25519 ")
        .is_some_and(|s| b64(s) && s.len() <= 4096)
}

/// Assemble only the existing trusted provisioning steps. The private serial
/// transfer module separately handles compression, fixed receiver, ACKs and
/// deadlines. A malformed reviewed payload fails before any guest write.
pub fn render(plan: &BootstrapPlan, values: &TrustedPayloads<'_>) -> Result<String, &'static str> {
    if !plan.needed() {
        return Ok(String::new());
    }
    let mut out = String::from("set -e");
    if plan.upgrade_mount {
        let token = values
            .mount_token
            .filter(|s| hex(s, 16))
            .ok_or("invalid mount token")?;
        let relay = values.relay.as_ref().ok_or("missing reviewed relay")?;
        let service = values
            .mount_service
            .as_ref()
            .ok_or("missing reviewed service")?;
        if [relay, service]
            .iter()
            .any(|a| !b64(a.encoded) || !hex(a.sha256, 64))
        {
            return Err("invalid mount payload");
        }
        out.push_str("\nmount_stage_0='' ; mount_stage_1='' ; stage='' ; trap 'for f in \"$mount_stage_0\" \"$mount_stage_1\" \"$stage\"; do if [ -n \"$f\" ]; then sudo -n rm -f -- \"$f\"; fi; done' EXIT");
        for (index, (asset, path, mode, decode)) in [
            (relay, "/usr/local/sbin/lyra-mounts", "0755", " | gzip -d"),
            (
                service,
                "/etc/systemd/system/lyra-mounts.service",
                "0644",
                "",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            write!(out,"\nstage=$(sudo -n mktemp {path}.XXXXXX)\nprintf %s {} | base64 -d{decode} | sudo -n tee \"$stage\" >/dev/null\nprintf '%s  %s\\n' {} \"$stage\" | sudo -n sha256sum -c - >/dev/null\nsudo -n chmod {mode} \"$stage\"\nmount_stage_{index}=$stage",asset.encoded,asset.sha256).unwrap();
        }
        write!(out,"\nsudo -n systemctl stop lyra-mounts.service\nsudo -n mv -fT \"$mount_stage_0\" /usr/local/sbin/lyra-mounts\nsudo -n mv -fT \"$mount_stage_1\" /etc/systemd/system/lyra-mounts.service\nstage=''\necho LYRA_MOUNT_BEGIN_{token}\nsudo -n systemctl daemon-reload\nsudo -n systemctl enable --now lyra-mounts.service").unwrap();
    }
    if plan.pending.contains(&Device::Ssh) {
        let key = values
            .ssh_public
            .filter(|s| public_key(s))
            .ok_or("invalid local SSH public key")?;
        write!(out,"\nmkdir -p ~/.ssh && chmod 700 ~/.ssh\ngrep -qsFx '{key}' ~/.ssh/authorized_keys || echo '{key}' >> ~/.ssh/authorized_keys\nchmod 600 ~/.ssh/authorized_keys\necho {SSH_CONFIG_B64} | base64 -d | sudo -n tee /etc/ssh/sshd_config.d/01-lyra-local.conf >/dev/null\nsudo -n ssh-keygen -A\nsudo -n systemctl enable ssh\nsudo -n systemctl restart ssh\necho LYRA_PIN $(cat /etc/ssh/ssh_host_ed25519_key.pub)").unwrap();
    }
    if plan.upgrade_forward {
        write!(out,"\necho {SSH_CONFIG_B64} | base64 -d | sudo -n tee /etc/ssh/sshd_config.d/01-lyra-local.conf >/dev/null\nsudo -n chmod 600 /etc/ssh/sshd_config.d/01-lyra-local.conf\nsudo -n /usr/sbin/sshd -t\nsudo -n systemctl reload ssh\necho LYRA_FORWARD_READY").unwrap();
    }
    if plan.pending.contains(&Device::Bridge) {
        out.push_str("\necho 'SUBSYSTEM==\"virtio-ports\", ATTR{name}==\"org.lyra.host\", GROUP=\"ubuntu\", MODE=\"0660\"' | sudo -n tee /etc/udev/rules.d/99-lyra-host.rules >/dev/null\nsudo -n udevadm control --reload\nsudo -n udevadm trigger --subsystem-match=virtio-ports");
    }
    if plan.pending.contains(&Device::Region) {
        let region = region_script(
            values.region.ok_or("missing trusted regional settings")?,
            values.region_online,
        )?;
        write!(
            out,
            "\nsh -s <<'LYRA_REGION' || echo LYRA_REGION_ERROR\n{region}\nLYRA_REGION"
        )
        .unwrap();
    }
    out.push_str("\necho LYRA_DEVICES_READY");
    Ok(out)
}

/// Typed effect boundary, no filesystem paths or arbitrary marker names. The
/// implementation must retain caller-owned trusted renderer/asset policies,
/// use the native serial session, verified key pin and existing native state
/// owner transactions. Returning an error stops the sequence immediately.
/// In particular, successful mount/forward commits are not rolled back if a
/// later SSH verification fails; this matches the existing one-time bootstrap.
pub trait BootstrapIo {
    type Error;
    fn wait_prompt(&mut self, timeout: u32) -> Result<(), Self::Error>;
    fn transfer(&mut self, plan: &BootstrapPlan) -> Result<u64, Self::Error>;
    fn wait_devices(&mut self, after: u64, timeout: u32) -> Result<(), Self::Error>;
    fn wait_region(&mut self, after: u64, timeout: u32) -> Result<RegionOutcome, Self::Error>;
    fn record_region(
        &mut self,
        outcome: RegionOutcome,
        install_seconds: Option<u32>,
    ) -> Result<(), Self::Error>;
    fn export_locale(&mut self, selected: bool) -> Result<(), Self::Error>;
    fn wait_mount(&mut self, after: u64, key: &str, timeout: u32) -> Result<(), Self::Error>;
    fn commit_mount(&mut self) -> Result<(), Self::Error>;
    fn wait_forward(&mut self, after: u64, timeout: u32) -> Result<(), Self::Error>;
    fn commit_forward(&mut self) -> Result<(), Self::Error>;
    fn wait_ssh_pin(&mut self, after: u64, timeout: u32) -> Result<String, Self::Error>;
    fn pin_ssh(&mut self, key: &str) -> Result<(), Self::Error>;
    fn verify_ssh(&mut self) -> Result<(), Self::Error>;
    fn remove_ssh_marker(&mut self) -> Result<(), Self::Error>;
    fn clear_pending(&mut self, done: &[Device]) -> Result<(), Self::Error>;
}

pub fn execute<I: BootstrapIo>(
    plan: &BootstrapPlan,
    keys: &[&str],
    io: &mut I,
) -> Result<(), I::Error> {
    if !plan.needed() {
        return Ok(());
    }
    io.wait_prompt(150)?;
    let after = io.transfer(plan)?;
    let mut pending = plan.pending.clone();
    let region = pending.contains(&Device::Region);
    io.wait_devices(after, if region { 90 } else { 45 })?;
    if region {
        let outcome = io.wait_region(after, 2)?;
        io.record_region(
            outcome,
            (outcome == RegionOutcome::Installing).then_some(900),
        )?;
        if matches!(
            outcome,
            RegionOutcome::Ready | RegionOutcome::Missing | RegionOutcome::Installing
        ) {
            io.export_locale(outcome == RegionOutcome::Ready)?;
        }
        if outcome != RegionOutcome::Ready {
            // Legacy list.remove removed exactly the first instance.
            if let Some(idx) = pending.iter().position(|x| *x == Device::Region) {
                pending.remove(idx);
            }
        }
    }
    if plan.upgrade_mount {
        for key in keys {
            io.wait_mount(after, key, 45)?;
        }
        io.commit_mount()?;
    }
    if plan.upgrade_forward {
        io.wait_forward(after, 2)?;
        io.commit_forward()?;
    }
    if pending.is_empty() {
        return Ok(());
    }
    if pending.contains(&Device::Ssh) {
        let key = io.wait_ssh_pin(after, 2)?;
        io.pin_ssh(&key)?;
        io.verify_ssh()?;
        io.remove_ssh_marker()?;
    }
    io.clear_pending(&pending)
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn presets_are_unique_and_drive_both_scripts() {
        let mut keys = std::collections::HashSet::new();
        for &(key, _, _, zone, locale) in REGIONS {
            assert!(keys.insert(key));
            assert_eq!(region_preset(key), Some((zone, locale)));
            for online in [false, true] {
                let script = region_script(key, online).unwrap();
                assert!(script.contains(&format!("set-timezone {zone}\n")));
                assert!(script.contains(&format!("LANG={locale}.UTF-8")));
                assert_eq!(script.contains("apt-get"), online && locale != "C");
            }
        }
        assert_eq!(keys.len(), 26);
        assert!(region_script("utc\0", false).is_err());
    }

    #[test]
    fn historical_keys_and_devices() {
        let required = ["memory", "ssh", "bridge", "pending"];
        assert!(hardware_keys(required));
        assert!(hardware_keys(required.into_iter().chain(["profile", "cpus", "region"])));
        assert!(!hardware_keys(required.into_iter().chain(["extra"])));
        assert!(!hardware_keys(required.into_iter().chain(["ssh"])));
        assert!(!hardware_keys(["memory", "ssh", "bridge", "region"]));
        for device in [Device::Ssh, Device::Bridge, Device::Region] {
            assert_eq!(Device::from_name(device.name()), Some(device));
        }
        assert_eq!(Device::from_name("ssh\0"), None);
    }

    #[test]
    fn stored_ssh_and_repeated_pending() {
        assert!(needs_ssh_keys(true, false));
        assert_eq!(
            stored_devices(["ssh", "region", "ssh"]).unwrap(),
            [Device::Ssh, Device::Region, Device::Ssh]
        );
        assert!(stored_devices(["bridge", ""]).is_none());
    }

    #[test]
    fn hardware_effects_stop_on_first_failure() {
        let update = HardwareUpdate {
            region_changed: true,
            ssh: true,
            has_keys: false,
            bridge: true,
            was_bridge: false,
        };
        for fail in 0..=4 {
            let step = std::cell::Cell::new(0);
            let record = |op| {
                assert_eq!(step.get(), op);
                step.set(op + 1);
                if fail == op { Err(op) } else { Ok(()) }
            };
            let result = update.apply(
                &[Device::Region, Device::Region],
                || record(0),
                || record(1),
                || record(2).map(|_| true),
                |pending| {
                    assert_eq!(pending, [Device::Region, Device::Region, Device::Ssh, Device::Bridge]);
                    record(3)
                },
            );
            assert_eq!(result, if fail < 4 { Err(fail) } else { Ok(true) });
            assert_eq!(step.get(), (fail + 1).min(4));
        }
    }

    #[test]
    fn region_commit_error_is_recorded_once() {
        let mut recorded = None;
        let status = region_poll(
            true,
            true,
            RegionStatus::Installing,
            || Ok::<_, ()>(LocaleEvidence::Ready),
            || panic!("ready outranks expiry"),
            || Ok(false),
            |result| {
                recorded = Some(result);
                Ok(())
            },
        );
        assert_eq!(status, Ok(RegionStatus::Error));
        assert_eq!(recorded, Some(RegionStatus::Error));
    }

    #[test]
    fn profile_boundaries_and_precedence() {
        assert!(validate_identity("user_1", "a.b-1", "/var/tmp").is_ok());
        assert!(validate_identity(&"a".repeat(32), &"b".repeat(63), "/tmp").is_ok());
        for user in ["", "root", "1a", "U", "x\0", &"a".repeat(33)] {
            assert_eq!(validate_identity(user, "", ""), Err(c"Недопустимое имя пользователя"));
        }
        for host in ["", "A", "a.", "a..b", "-x", "x-", "a_1", &"x".repeat(64)] {
            assert_eq!(validate_identity("a", host, ""), Err(c"Недопустимое имя компьютера"));
        }
        assert!(validate_identity("a", "b", "/tmp/").is_err());
    }

    #[test]
    fn owner_hardware_and_identifiers() {
        assert!(valid_vm_name("lyra-qemu-a"));
        assert!(!valid_vm_name("lyra-qemu-A"));
        assert!(!valid_vm_name("lyra-qemu-a/b"));
        for size in [2, 3, 1024, 1025, u64::MAX] {
            assert_eq!(valid_disk_size(size), matches!(size, 3 | 1024));
        }
        for memory in [0, 1023, 1024, 1536, 2048, 3072, 4096, 5120, 6144, 7168, 8192, 8193, 9216, u32::MAX] {
            for cpus in 0..=9 {
                assert_eq!(
                    validate_resources(memory, cpus).is_ok(),
                    (1024..=8192).contains(&memory) && memory % 1024 == 0 && (1..=8).contains(&cpus)
                );
            }
        }
    }
}
