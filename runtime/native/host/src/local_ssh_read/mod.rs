//! Shared private pinned SSH read primitives. Only internal typed caller
//! chooses fixed commands; the ordinary worker exposes no shell endpoint.
use crate::{
    error::{Error, Result},
    state::StateRoot,
};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
mod identity;
mod environment_guest;
mod environment_network;
mod environment_netro;
pub(crate) mod terminal;
mod jobs;
mod registry;
pub(in crate::qmp_registry) use registry::LaunchSsh;
mod process;
mod locale_packages;
mod paseo_packages;
pub(crate) mod paseo_link;
mod query;
pub(in crate::qmp_registry) use identity::Identity;
pub(in crate::qmp_registry) use jobs::Job;
#[allow(unused_imports)] // existing staged archive adapter shares cleanup/drain
pub(in crate::qmp_registry) use process::{cleanup, drain, nonblocking, ReadRunner, Reply};
pub(in crate::qmp_registry) use query::Query;
#[allow(unused_imports)] // existing staged guest-status adapter shares parser
pub(crate) use query::ToolGroup;
#[allow(dead_code)] // existing staged bootstrap readiness
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Readiness {
    Ready,
    HostPinRejected,
    Unavailable,
}
fn stale() -> Error {
    Error::Project("VM SSH identity or generation changed")
}

#[cfg(test)]
mod tests;

/// Captured per-generation SSH key set for the clean offline owner. Never
/// returns private material, takes caller commands or repairs stale pins.
pub(crate) struct CleanSsh {
    identity: Identity,
    fingerprint: String,
}
impl CleanSsh {
    pub(crate) fn capture(
        state: Arc<StateRoot>,
        name: &str,
        vm: (u64, u64),
        port: u16,
        signature: [u8; 32],
    ) -> Result<Self> {
        let identity = Identity::capture(state.clone(), name, vm, port)?;
        if identity.signature() != signature {
            return Err(stale());
        }
        let fingerprint = clean_fingerprint(&state.clean_ssh_host_public(name)?)?;
        identity.check()?;
        Ok(Self {
            identity,
            fingerprint,
        })
    }
    /// One-time migration of the old generated guest hostname to the
    /// human-readable VM suffix. Never overwrite an owner-customized name.
    /// No guest-provided content is interpolated into the command.
    pub(crate) fn shorten_default_hostname(&self, name: &str) -> Result<()> {
        self.check()?;
        let command = default_hostname_migration(name).ok_or(Error::Invalid)?;
        let mut runner = ReadRunner::default();
        let reply = runner.run(&mut self.identity.fixed_command(&command)?, Duration::from_secs(8));
        if !runner.ready_to_shutdown() {
            std::process::exit(1);
        }
        self.check()?;
        // Name migration is best-effort; do not make a legitimately running
        // SSH terminal unavailable on a custom/minimal guest without hostnamectl.
        let _ = reply;
        Ok(())
    }
    pub(crate) fn open_terminal(&self) -> Result<terminal::Terminal> {
        self.check()?;
        let terminal = terminal::Terminal::start(&self.identity)?;
        self.check()?;
        Ok(terminal)
    }
    pub(crate) fn connect_paseo(&self)->Result<paseo_link::Link> {
        self.check()?;
        paseo_link::Link::start(self.identity.duplicate()?)
    }
    pub(crate) fn stage_paseo(&self,state:&Arc<StateRoot>)->Result<()> {
        paseo_packages::stage(self,state)
    }
    pub(crate) fn check(&self) -> Result<()> {
        self.identity.check()
    }
    pub(crate) fn port(&self) -> u16 {
        self.identity.port
    }
    pub(crate) fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub(crate) fn owner_profile(&self) -> Result<(String, String)> {
        self.identity.owner_profile()
    }
    /// One explicitly requested fixed read, no user commands or credentials.
    /// The current owner anchors the OpenSSH child and may not continue if
    /// child cleanup cannot be proven.
    pub(crate) fn verify_ready(&self) -> Result<Readiness> {
        self.check()?;
        let mut runner = ReadRunner::default();
        let reply = runner.run(&mut self.identity.command()?, Duration::from_secs(5));
        if !runner.ready_to_shutdown() {
            std::process::exit(1);
        }
        self.check()?;
        Ok(reply.map_or(Readiness::Unavailable, |r| r.readiness()))
    }
    /// One explicitly owner-requested HTTPS check through the guest's
    /// existing local proxy. Only the parsed IP is returned, never raw text.
    /// Local owner diagnostics use three independent fixed probes in
    /// parallel, not an arbitrary command supplied by the UI.
    pub(crate) fn environment_checks(&self, proxy: Option<&str>) -> Result<(Vec<serde_json::Value>,serde_json::Value,&'static str)> {
        self.check()?;
        let (guest, network, netro) = std::thread::scope(|scope| {
            let guest = scope.spawn(|| environment_guest::collect(self));
            let network = scope.spawn(|| environment_network::collect_with_ipnet(self, proxy));
            let netro = scope.spawn(|| environment_netro::collect(self));
            (guest.join(), network.join(), netro.join())
        });
        let mut rows = guest.map_err(|_| Error::State("Guest diagnostic worker failed"))?;
        let (network_rows, ipnet, ipv6)=network.map_err(|_| Error::State("Network diagnostic worker failed"))?;
        rows.extend(network_rows);
        rows.extend(netro.map_err(|_| Error::State("Local diagnostic worker failed"))?);
        self.check()?;
        Ok((rows,ipnet,ipv6))
    }
    /// Optional independent public threat list source lookup.
    pub(crate) fn ip_intelligence_check(&self, proxy: &str) -> Result<Vec<serde_json::Value>> {
        self.check()?;
        let rows = environment_network::collect_ip_intelligence(self, proxy);
        self.check()?;
        Ok(rows)
    }
    pub(crate) fn external_ip(&self,proxy:&str)->Result<Option<std::net::IpAddr>>{
        let command=match proxy{
            "http://127.0.0.1:3128"=>"env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time 10 --connect-timeout 4 --noproxy '' --proxy http://127.0.0.1:3128 --proto '=https' --max-filesize 64 https://api.ipify.org",
            "socks5h://127.0.0.1:1080"=>"env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/curl -q --silent --fail --max-time 10 --connect-timeout 4 --noproxy '' --proxy socks5h://127.0.0.1:1080 --proto '=https' --max-filesize 64 https://api.ipify.org",
            _=>return Err(Error::Invalid),
        };
        self.check()?;
        let mut runner=ReadRunner::default();
        let reply=runner.run(&mut self.identity.fixed_command(command)?,Duration::from_secs(15));
        if !runner.ready_to_shutdown(){std::process::exit(1);}
        self.check()?;
        Ok(reply.ok().filter(|r|r.status.success()&&!r.host_pin_rejected).and_then(|r|parse_external_ip(&r.stdout)))
    }
    /// Standard Ubuntu locale, preferred UI language and timezone only.
    /// No arbitrary shell input, no clock skew, no host identity changes.
    pub(crate) fn apply_environment(&self,region:&str,language:&str,timezone:&str)->Result<()>{
        use lyra_runtime_core::vm_lifecycle::region_preset;
        let (_,region)=region_preset(region).ok_or(Error::Invalid)?;
        let (_,language)=region_preset(language).ok_or(Error::Invalid)?;
        let (zone,_)=region_preset(timezone).ok_or(Error::Invalid)?;
        // All interpolated values come exclusively from the built-in catalog.
        // Missing language data is installed through the fixed host-side
        // signed APT file repository; the guest never needs Internet.
        locale_packages::ensure(self, region, language)?;
        let command=format!(r#"set -eu
export LC_ALL=C
for l in {region} {language}; do
  if ! /usr/bin/locale -a | /usr/bin/grep -Fxiq -- "$l.utf8"; then
    test -r "/usr/share/i18n/locales/$l" || exit 42
    sudo -n /usr/bin/localedef -i "$l" -f UTF-8 "$l.UTF-8"
    /usr/bin/locale -a | /usr/bin/grep -Fxiq -- "$l.utf8" || exit 42
  fi
done
sudo -n /usr/bin/timedatectl set-timezone '{zone}'
sudo -n /usr/bin/localectl set-locale 'LANG={region}.UTF-8' 'LC_MESSAGES={language}.UTF-8'
test "$(/usr/bin/timedatectl show -p Timezone --value)" = '{zone}'
/usr/bin/localectl status | /usr/bin/grep -Fq 'LANG={region}.UTF-8'
if test '{language}' != '{region}'; then
  /usr/bin/localectl status | /usr/bin/grep -Fq 'LC_MESSAGES={language}.UTF-8'
fi
printf 'LYRA_ENV_OK\n'
"#);
        self.check()?;
        let mut runner=ReadRunner::default();
        let reply=runner.run(&mut self.identity.fixed_command(&command)?,Duration::from_secs(25));
        if !runner.ready_to_shutdown(){std::process::exit(1);}
        self.check()?;
        let r=reply?;
        if r.status.code()==Some(42){return Err(Error::Project("Не удалось подготовить выбранную локаль Ubuntu из языковых пакетов"))}
        if r.status.success()&&r.stdout==b"LYRA_ENV_OK\n"{Ok(())}
        else {Err(Error::Project("Ubuntu не подтвердила изменение локали и часового пояса"))}
    }

}

fn default_hostname_migration(name: &str) -> Option<String> {
    let short = crate::provision::guest_hostname(name)?;
    // Both strings consist only of validated ASCII lowercase/digits/hyphens.
    // The guest runtime hostname and its static configuration must both be
    // the original default; preserve any existing custom name.
    Some(format!(r#"set -eu
if [ "$(/usr/bin/hostname)" = '{name}' ] && [ "$(/usr/bin/hostnamectl --static)" = '{name}' ]; then
  sudo -n /usr/bin/hostnamectl set-hostname '{short}'
fi
"#))
}
fn parse_external_ip(data:&[u8])->Option<std::net::IpAddr>{
    if data.len()>64{return None}
    let s=std::str::from_utf8(data).ok()?.trim();
    let ip=s.parse::<std::net::IpAddr>().ok()?;
    match ip{
        std::net::IpAddr::V4(v) if v.is_loopback()||v.is_private()||v.is_unspecified()||v.is_link_local()||v.is_broadcast()||v.is_multicast()=>None,
        std::net::IpAddr::V6(v) if v.is_loopback()||v.is_unspecified()||v.is_multicast()||v.is_unique_local()||v.is_unicast_link_local()=>None,
        _=>Some(ip)
    }
}
#[cfg(test)]
mod network_check_tests{
    use super::*;
    #[test]fn only_public_ip_reply(){
        assert_eq!(parse_external_ip(b"203.0.113.42\n").unwrap().to_string(),"203.0.113.42");
        for bad in [b"127.0.0.1".as_slice(),b"::1",b"10.0.0.1",b"fe80::1",b"not an ip",b"203.0.113.42 extra"]{assert!(parse_external_ip(bad).is_none());}
    }
}
// SSH Ed25519 public keys contain one 51-byte wire blob (algorithm string
// and 32-byte key). Hash the binary blob exactly as OpenSSH fingerprints do.
fn clean_fingerprint(public: &str) -> Result<String> {
    use sha2::{Digest, Sha256};
    let body = public.strip_prefix("ssh-ed25519 ").ok_or_else(stale)?;
    if body.len() != 68 {
        return Err(stale());
    }
    let mut blob = Vec::with_capacity(51);
    for chunk in body.as_bytes().chunks_exact(4) {
        let mut n = 0u32;
        for c in chunk {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return Err(stale()),
            };
            n = (n << 6) | u32::from(v);
        }
        blob.extend_from_slice(&n.to_be_bytes()[1..]);
    }
    if blob.len() != 51 || &blob[..15] != b"\0\0\0\x0bssh-ed25519" || &blob[15..19] != b"\0\0\0\x20"
    {
        return Err(stale());
    }
    Ok(format!(
        "SHA256:{}",
        crate::owner::local::encode_base64(&Sha256::digest(blob)).trim_end_matches('=')
    ))
}
