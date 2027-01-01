//! The host is the sole downloader. A short-lived, root-owned file repository
//! inside the pinned guest is populated only by SSH stdin. APT verifies each
//! Ubuntu InRelease and the indexes/packages against the guest's archive keyring.
//! No SSH port forwarding, guest Internet, arbitrary URI, or arbitrary apt
//! package request is admitted by this adapter.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, OpenOptions},
    io::{BufRead, BufReader, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const SUITES: [&str; 3] = ["noble", "noble-updates", "noble-security"];
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
const CACHE_LIMIT: u64 = 192 * 1024 * 1024;
const MAX_DEBS: usize = 8;
const INDEX_LIMIT: u64 = 128 * 1024 * 1024;
const DOWNLOAD: Error = Error::Project("Mac не смог скачать официальные языковые пакеты Ubuntu");
const TRANSFER: Error =
    Error::Project("Не удалось передать языковые пакеты в Ubuntu через локальное управление");
const SIGNATURE: Error = Error::Project(
    "Ubuntu не подтвердила подпись или целостность локального репозитория языковых пакетов",
);
const PLAN: Error =
    Error::Project("Ubuntu запросила неподдерживаемые зависимости языковых пакетов");
const PLAN_COMMAND: Error =
    Error::Project("APT не смог вычислить зависимости выбранных языковых пакетов");
const PLAN_RECORD: Error =
    Error::Project("APT вернул запись пакета за пределами разрешённого локального репозитория");
const INSTALL: Error =
    Error::Project("Ubuntu не смогла установить языковые пакеты из локального кеша");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arch {
    Arm64,
    Amd64,
}
impl Arch {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "arm64" => Ok(Self::Arm64),
            "amd64" => Ok(Self::Amd64),
            _ => Err(PLAN),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::Amd64 => "amd64",
        }
    }
    fn origin(self) -> &'static str {
        match self {
            Self::Arm64 => "https://ports.ubuntu.com/ubuntu-ports",
            Self::Amd64 => "https://archive.ubuntu.com/ubuntu",
        }
    }
}
fn language_pack(language: &str) -> Option<String> {
    let (code, _) = language.split_once('_')?;
    // These are the only non-English languages in the built-in region catalog.
    if matches!(
        code,
        "de" | "es" | "it" | "nl" | "pl" | "pt" | "ru" | "tr" | "fi" | "fr" | "cs" | "sv" | "ja"
    ) {
        Some(format!("language-pack-{code}"))
    } else {
        None
    }
}
fn private_dir(path: &Path) -> Result<()> {
    if !path.exists() {
        DirBuilder::new().mode(0o700).create(path)?;
    }
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || path.canonicalize()? != path
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(())
}
fn regular(path: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.nlink() != 1
        || m.len() == 0
        || m.len() > FILE_LIMIT
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(f)
}
fn create_empty(path: &Path) -> Result<()> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    Ok(())
}
struct JobDir(PathBuf);
impl Drop for JobDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_child(cmd: &mut Command, duration: Duration, input: Option<File>) -> Result<Reply> {
    let mut runner = ReadRunner::default();
    let result = if let Some(f) = input {
        runner.run_package_file(cmd, duration, f)
    } else {
        runner.run(cmd, duration)
    };
    if !runner.ready_to_shutdown() {
        std::process::exit(1);
    }
    if std::env::var_os("LYRA_LOCALE_DIAGNOSTIC").is_some_and(|v| v == "1")
        && !result.as_ref().is_ok_and(|r| r.status.success())
    {
        eprintln!(
            "locale package diagnostic stderr: {:?}",
            String::from_utf8_lossy(runner.diagnostic_stderr())
                .chars()
                .take(1800)
                .collect::<String>()
        );
    }
    result
}
fn guest(ssh: &CleanSsh, command: &str, duration: Duration, input: Option<File>) -> Result<Reply> {
    ssh.check()?;
    let reply = run_child(&mut ssh.identity.fixed_command(command)?, duration, input);
    ssh.check()?;
    reply
}
fn guest_ok(
    ssh: &CleanSsh,
    command: &str,
    duration: Duration,
    input: Option<File>,
    err: Error,
) -> Result<Vec<u8>> {
    let reply = guest(ssh, command, duration, input)?;
    if reply.host_pin_rejected || !reply.status.success() {
        if std::env::var_os("LYRA_LOCALE_DIAGNOSTIC").is_some_and(|v| v == "1") {
            eprintln!(
                "locale package stage {} status {:?}",
                err.message(),
                reply.status.code()
            );
            // Disabled normally. Used only on the synthetic diagnostic fixture.
            let raw = String::from_utf8_lossy(&reply.stdout);
            eprintln!(
                "locale package diagnostic stdout: {:?}",
                raw.chars().take(1800).collect::<String>()
            );
        }
        return Err(err);
    }
    Ok(reply.stdout)
}
fn download(arch: Arch, path: &str, dst: &Path) -> Result<()> {
    // The path comes from fixed metadata paths or the strict signed-plan parser.
    create_empty(dst)?;
    let url = format!("{}/{}", arch.origin(), path);
    let reply = run_child(
        Command::new("/usr/bin/curl")
            .env_clear()
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--fail",
                "--proto",
                "=https",
                "--noproxy",
                "*",
                "--connect-timeout",
                "8",
                "--max-time",
                "45",
                "--max-filesize",
                "33554432",
                "--output",
            ])
            .arg(dst)
            .arg(url),
        Duration::from_secs(50),
        None,
    );
    if !reply.is_ok_and(|r| r.status.success()) || regular(dst).is_err() {
        let _ = fs::remove_file(dst);
        return Err(DOWNLOAD);
    }
    Ok(())
}
fn safe_component(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 180
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'~'))
}
#[derive(Debug, PartialEq, Eq)]
struct Deb {
    path: String,
    size: u64,
}
// APT URI-escapes '+' and '~' in some versions. Decode only these known
// filename characters, never encoded separators, dots, controls or percent.
fn decoded_path(path: &str) -> Result<String> {
    let mut out = String::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        let b = path.as_bytes()[i];
        if b == b'%' {
            let pair = path.get(i + 1..i + 3).ok_or(PLAN_RECORD)?;
            if pair.eq_ignore_ascii_case("2b") {
                out.push('+')
            } else if pair.eq_ignore_ascii_case("7e") {
                out.push('~')
            } else {
                return Err(PLAN_RECORD);
            };
            i += 3;
        } else if b.is_ascii() {
            out.push(b as char);
            i += 1;
        } else {
            return Err(PLAN_RECORD);
        }
    }
    Ok(out)
}
fn plan_entries(text: &str, repo: &str, arch: Arch, packs: &[String]) -> Result<Vec<Deb>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        // APT's --print-uris includes normal progress/summary lines; exact
        // quoted URI records are the only data we consume from the guest.
        if !line.starts_with('\'') {
            continue;
        }
        let end = line[1..].find('\'').ok_or(PLAN)? + 1;
        let uri = &line[1..end];
        let p1 = format!("file:{repo}/");
        let p2 = format!("file://{repo}/");
        let path = uri
            .strip_prefix(&p1)
            .or_else(|| uri.strip_prefix(&p2))
            .ok_or(PLAN)?;
        let path = decoded_path(path)?;
        let parts: Vec<_> = path.split('/').collect();
        if parts.len() != 5
            || parts[0] != "pool"
            || parts[1] != "main"
            || !parts.iter().all(|s| safe_component(s))
        {
            return Err(PLAN);
        }
        let name = parts[4];
        let package = name.split_once('_').ok_or(PLAN)?.0;
        let allowed = matches!(package, "locales" | "libc-l10n")
            || packs
                .iter()
                .any(|p| package == p || package == format!("{p}-base"));
        if !allowed
            || !(name.ends_with("_all.deb") || name.ends_with(&format!("_{}.deb", arch.name())))
        {
            return Err(PLAN);
        }
        let source_ok = if matches!(package, "locales" | "libc-l10n") {
            parts[2] == "g" && parts[3] == "glibc"
        } else {
            parts[2] == "l" && parts[3] == package
        };
        if !source_ok {
            return Err(PLAN);
        }
        let mut rest = line[end + 1..].split_whitespace();
        let _destination = rest.next().ok_or(PLAN)?;
        let size = rest
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| *n > 0 && *n <= FILE_LIMIT)
            .ok_or(PLAN)?;
        if !seen.insert(path.clone()) || out.len() >= MAX_DEBS {
            return Err(PLAN);
        }
        out.push(Deb { path, size });
    }
    if out.is_empty() {
        return Err(PLAN);
    }
    Ok(out)
}
fn transfer(ssh: &CleanSsh, repo: &str, path: &str, file: &Path) -> Result<()> {
    // Every component was generated internally or validated by plan_entries.
    if !path.split('/').all(safe_component) {
        return Err(TRANSFER);
    }
    let parent = path.rsplit_once('/').ok_or(TRANSFER)?.0;
    let input = regular(file)?;
    let n = input.metadata()?.len();
    let command = format!("set -eu; sudo -n /usr/bin/install -d -m 755 '{repo}/{parent}'; sudo -n /usr/bin/tee '{repo}/{path}' >/dev/null; sudo -n /usr/bin/chmod 644 '{repo}/{path}'; test \"$(/usr/bin/wc -c < '{repo}/{path}' | /usr/bin/tr -d ' ')\" = '{n}'");
    guest_ok(
        ssh,
        &command,
        Duration::from_secs(30),
        Some(input),
        TRANSFER,
    )?;
    Ok(())
}
fn apt_command(repo: &str) -> String {
    // Exact local file sources. No sourceparts or normal list/cache mutation.
    // InRelease is mandatory; no unauthenticated or insecure apt modes.
    format!("sudo -n /usr/bin/env DEBIAN_FRONTEND=noninteractive LC_ALL=C /usr/bin/timeout --signal=TERM --kill-after=5 110 /usr/bin/apt-get -o Dir::Etc::sourcelist='{repo}/sources.list' -o Dir::Etc::sourceparts=- -o Dir::State::lists='{repo}/lists' -o Dir::Cache::archives='{repo}/archives' -o Acquire::By-Hash=false -o Acquire::Languages=none -o Acquire::IndexTargets::deb::DEP-11::DefaultEnabled=false -o Acquire::AllowInsecureRepositories=false -o Acquire::AllowDowngradeToInsecureRepositories=false -o APT::Get::AllowUnauthenticated=false -o Acquire::Retries=0 -o DPkg::Lock::Timeout=15 -o APT::Get::List-Cleanup=0")
}
// Only exact filenames and sizes already present in official HTTPS metadata
// can cause a package GET. Guest APT additionally verifies the signed Release
// and the package content from its own archive trust root.
fn official_records<R: BufRead>(
    reader: R,
    debs: &[Deb],
    records: &mut BTreeMap<String, String>,
) -> Result<()> {
    let mut filename = None;
    let mut size = None;
    let mut hash = None;
    let mut total = 0u64;
    for line in reader.lines() {
        let line = line?;
        total += line.len() as u64 + 1;
        if total >= INDEX_LIMIT || line.len() > 256 * 1024 {
            return Err(SIGNATURE);
        }
        if line.is_empty() {
            if let Some(path) = filename.take() {
                if debs.iter().any(|d| d.path == path && Some(d.size) == size) {
                    let sha: String = hash.take().ok_or(SIGNATURE)?;
                    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(SIGNATURE);
                    }
                    if records
                        .insert(path, sha.clone())
                        .is_some_and(|prior| prior != sha)
                    {
                        return Err(SIGNATURE);
                    }
                }
            }
            size = None;
            hash = None;
        } else if let Some(value) = line.strip_prefix("Filename: ") {
            filename = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("Size: ") {
            size = value.parse::<u64>().ok();
        } else if let Some(value) = line.strip_prefix("SHA256: ") {
            hash = Some(value.to_owned());
        }
    }
    // Ubuntu Packages records are separated by an empty line; a truncated
    // last record cannot be admitted.
    Ok(())
}
// Tie the additional host-readable index to the identical InRelease file
// already handed to APT for signature verification, so mirror rotation
// cannot silently produce a different authorized package list.
fn verify_index(release: &Path, relative: &str, file: &Path) -> Result<()> {
    let mut sha_section = false;
    for line in BufReader::new(regular(release)?).lines() {
        let line = line?;
        if line == "SHA256:" {
            sha_section = true;
            continue;
        }
        if !sha_section {
            continue;
        }
        if !line.starts_with(' ') {
            break;
        }
        let mut fields = line.split_whitespace();
        let sha = fields.next().ok_or(SIGNATURE)?;
        let size = fields
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or(SIGNATURE)?;
        let path = fields.next().ok_or(SIGNATURE)?;
        if path == relative {
            let deb = Deb {
                path: relative.into(),
                size,
            };
            if fields.next().is_none() && file_matches(&mut regular(file)?, &deb, sha)? {
                return Ok(());
            }
            return Err(SIGNATURE);
        }
    }
    Err(SIGNATURE)
}
fn verify_official_debs(arch: Arch, debs: &[Deb], job: &Path) -> Result<BTreeMap<String, String>> {
    let mut records = BTreeMap::new();
    for suite in SUITES {
        let path = job.join(format!("{suite}-host-packages.gz"));
        download(
            arch,
            &format!("dists/{suite}/main/binary-{}/Packages.gz", arch.name()),
            &path,
        )?;
        verify_index(
            &job.join(format!("{suite}-release")),
            &format!("main/binary-{}/Packages.gz", arch.name()),
            &path,
        )?;
        let gz = flate2::read::GzDecoder::new(regular(&path)?);
        official_records(BufReader::new(gz.take(INDEX_LIMIT)), debs, &mut records)?;
    }
    if records.len() != debs.len() {
        return Err(PLAN_RECORD);
    }
    Ok(records)
}
fn file_matches(file: &mut File, deb: &Deb, sha: &str) -> Result<bool> {
    use sha2::{Digest, Sha256};
    if file.metadata()?.len() != deb.size {
        return Ok(false);
    }
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()).eq_ignore_ascii_case(sha))
}
fn cached_deb(arch: Arch, deb: &Deb, sha: &str, cache: &Path, job: &Path) -> Result<PathBuf> {
    let name = deb.path.rsplit('/').next().ok_or(PLAN)?;
    let dst = cache.join(format!("{}-{name}", arch.name()));
    if let Ok(mut file) = regular(&dst) {
        if file_matches(&mut file, deb, sha)? {
            return Ok(dst);
        }
    }
    if fs::symlink_metadata(&dst).is_ok() {
        fs::remove_file(&dst)?;
    }
    let temp = job.join(format!("download-{name}"));
    download(arch, &deb.path, &temp)?;
    if !file_matches(&mut regular(&temp)?, deb, sha)? {
        return Err(SIGNATURE);
    }
    // Bounded cache, no broad removal. Evict only valid private cached .debs.
    let mut entries = Vec::new();
    let mut size = deb.size;
    for row in fs::read_dir(cache)? {
        let path = row?.path();
        if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
            (n.starts_with("arm64-") || n.starts_with("amd64-"))
                && n.ends_with(".deb")
                && safe_component(n)
        }) {
            let f = regular(&path)?;
            let m = f.metadata()?;
            size += m.len();
            entries.push((m.modified()?, m.len(), path));
        }
    }
    entries.sort_by_key(|r| r.0);
    for (_, n, p) in entries {
        if size <= CACHE_LIMIT {
            break;
        }
        fs::remove_file(&p)?;
        size -= n;
    }
    fs::rename(&temp, &dst)?;
    Ok(dst)
}

// Noble's locales depends on libc-bin, but APT may prefer the latest
// available libc even when the installed version is compatible. Hold the
// exact installed signed-archive generation rather than upgrade base libc.
fn libc_version(value: &str) -> Result<&str> {
    let suffix = value.strip_prefix("2.39-0ubuntu8").ok_or(PLAN)?;
    if suffix.is_empty()
        || suffix
            .strip_prefix('.')
            .is_some_and(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(value)
    } else {
        Err(PLAN)
    }
}
fn read_plan(
    ssh: &CleanSsh,
    apt: &str,
    names: &str,
    repo: &str,
    arch: Arch,
    packs: &[String],
) -> Result<Vec<Deb>> {
    let plan=guest_ok(ssh,&format!("{apt} --print-uris --download-only --yes --no-install-recommends --no-upgrade install {names}"),Duration::from_secs(25),None,PLAN_COMMAND)?;
    if std::env::var_os("LYRA_LOCALE_DIAGNOSTIC").is_some_and(|v| v == "1") {
        eprintln!(
            "locale package diagnostic plan: {:?}",
            String::from_utf8_lossy(&plan)
                .chars()
                .take(2200)
                .collect::<String>()
        );
    }
    plan_entries(
        std::str::from_utf8(&plan).map_err(|_| PLAN)?,
        repo,
        arch,
        packs,
    )
}

// Probe only actual locale support and installed requested translations before
// touching host Internet. C / English messages do not need language packs.
pub(super) fn ensure(ssh: &CleanSsh, region: &str, language: &str) -> Result<()> {
    let pack = language_pack(language);
    if region == "C" && language == "C" {
        return Ok(());
    }
    let pack_check = pack.as_ref().map(|p| format!("if ! /usr/bin/dpkg-query -W -f='${{db:Status-Abbrev}}' '{p}' 2>/dev/null | /usr/bin/grep -q '^ii '; then printf 'translation\\n'; fi")).unwrap_or_default();
    let command = format!(
        r#"set -eu
export LC_ALL=C
/usr/bin/grep -qx 'VERSION_CODENAME=noble' /etc/os-release || exit 42
/usr/bin/dpkg --print-architecture
printf 'libc6='; /usr/bin/dpkg-query -W -f='${{Version}}\n' libc6
printf 'libc-bin='; /usr/bin/dpkg-query -W -f='${{Version}}\n' libc-bin
for l in {region} {language}; do
  if ! /usr/bin/locale -a | /usr/bin/grep -Fxiq -- "$l.utf8" && ! test -r "/usr/share/i18n/locales/$l"; then printf 'locales\n'; break; fi
done
{pack_check}
"#
    );
    let probe = guest_ok(
        ssh,
        &command,
        Duration::from_secs(8),
        None,
        Error::Project("Не удалось определить пакеты локали поддерживаемой Ubuntu 24.04"),
    )?;
    let text = std::str::from_utf8(&probe).map_err(|_| PLAN)?;
    let mut lines = text.lines();
    let arch = Arch::parse(lines.next().ok_or(PLAN)?)?;
    let libc6 = libc_version(
        lines
            .next()
            .and_then(|s| s.strip_prefix("libc6="))
            .ok_or(PLAN)?,
    )?;
    let libcbin = libc_version(
        lines
            .next()
            .and_then(|s| s.strip_prefix("libc-bin="))
            .ok_or(PLAN)?,
    )?;
    let pin = format!("libc6={libc6} libc-bin={libcbin}");
    let mut requested = Vec::new();
    for line in lines {
        match line {
            "locales" if !requested.iter().any(|s| s == "locales") => {
                requested.push("locales".to_owned())
            }
            "translation" if pack.is_some() => requested.push(pack.clone().unwrap()),
            _ => return Err(PLAN),
        }
    }
    if requested.is_empty() {
        return Ok(());
    }

    let state = ssh.identity.state_path()?;
    let cache_parent = state.join("cache");
    private_dir(&cache_parent)?;
    let cache = cache_parent.join("locale-packages");
    private_dir(&cache)?;
    let nonce = crate::toolchain_registry::nonce()?;
    let job = JobDir(cache.join(format!("job-{nonce}")));
    private_dir(&job.0)?;
    let repo = format!("/var/tmp/lyra-locale-{nonce}");
    // Save state only in this typed guest job directory. Existing sources and
    // package-list caches are never edited. This directory is removed at end.
    let init=format!("set -eu; sudo -n /usr/bin/mkdir -m 755 '{repo}'; sudo -n /usr/bin/install -d -m 755 '{repo}/lists/partial' '{repo}/archives/partial'");
    guest_ok(ssh, &init, Duration::from_secs(8), None, TRANSFER)?;
    let result = (|| -> Result<()> {
        for suite in SUITES {
            for (relative, suffix) in [
                (format!("dists/{suite}/InRelease"), "release"),
                (
                    format!("dists/{suite}/main/binary-{}/Packages.xz", arch.name()),
                    "packages",
                ),
            ] {
                let file = job.0.join(format!("{suite}-{suffix}"));
                download(arch, &relative, &file)?;
                transfer(ssh, &repo, &relative, &file)?;
            }
        }
        let source=SUITES.iter().map(|suite|format!("deb [arch={} signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] file:{repo} {suite} main",arch.name())).collect::<Vec<_>>().join("\n")+"\n";
        // Keep the sources file strictly host-generated, transfer via stdin.
        let file = job.0.join("sources.list");
        create_empty(&file)?;
        fs::write(&file, source)?;
        let input = regular(&file)?;
        guest_ok(ssh,&format!("set -eu; sudo -n /usr/bin/tee '{repo}/sources.list' >/dev/null; sudo -n /usr/bin/chmod 644 '{repo}/sources.list'"),Duration::from_secs(8),Some(input),TRANSFER)?;
        let apt = apt_command(&repo);
        let mut names = format!("{} {pin}", requested.join(" "));
        guest_ok(
            ssh,
            &format!("{apt} update"),
            Duration::from_secs(120),
            None,
            SIGNATURE,
        )?;
        let packs = pack.into_iter().collect::<Vec<_>>();
        let debs = match read_plan(ssh, &apt, &names, &repo, arch, &packs) {
            Ok(debs) => debs,
            Err(Error::Project(_)) if requested.iter().any(|name| name == "locales") => {
                // The signed base Noble locales data is a compatible fallback
                // (glibc 2.39 ABI), and it never downgrades an installed locale.
                let selected = requested
                    .iter()
                    .map(|name| {
                        if name == "locales" {
                            "locales/noble"
                        } else {
                            name.as_str()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                names = format!("{selected} {pin}");
                read_plan(ssh, &apt, &names, &repo, arch, &packs)?
            }
            Err(e) => return Err(e),
        };
        let official = verify_official_debs(arch, &debs, &job.0)?;
        let mut cached = Vec::new();
        for deb in debs {
            let sha = official.get(&deb.path).ok_or(PLAN_RECORD)?;
            let file = cached_deb(arch, &deb, sha, &cache, &job.0)?;
            transfer(ssh, &repo, &deb.path, &file)?;
            cached.push(file);
        }
        // APT reads only the signed file: repository and checks package hashes
        // before dpkg. Both invocations have only the fixed signed file:
        // repository available; the guest has no remote package source.
        if let Err(e) = guest_ok(
            ssh,
            &format!(
                "{apt} --download-only --yes --no-install-recommends --no-upgrade install {names}"
            ),
            Duration::from_secs(110),
            None,
            SIGNATURE,
        ) {
            for file in cached {
                let _ = fs::remove_file(file);
            }
            return Err(e);
        }
        guest_ok(
            ssh,
            &format!("{apt} --yes --no-install-recommends --no-upgrade install {names}"),
            Duration::from_secs(120),
            None,
            INSTALL,
        )?;
        Ok(())
    })();
    // Do not clean a stale identity. The next boot can safely use a new job;
    // the guest may retain an incomplete private job only on interruption.
    if ssh.check().is_ok() {
        let _ = guest_ok(
            ssh,
            &format!("sudo -n /usr/bin/rm -rf -- '{repo}'"),
            Duration::from_secs(8),
            None,
            TRANSFER,
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_admits_only_exact_official_filename_size() {
        let path = "pool/main/g/glibc/locales_2.39-0ubuntu8_all.deb";
        let sha = "a".repeat(64);
        let debs = vec![Deb {
            path: path.into(),
            size: 100,
        }];
        let row = |name: &str, size: u64| {
            format!("Package: locales\nFilename: {name}\nSize: {size}\nSHA256: {sha}\n\n")
        };
        let mut records = BTreeMap::new();
        for text in [
            row(path, 99),
            row("pool/main/g/glibc/locales_2.39-0ubuntu8.1_all.deb", 100),
        ] {
            official_records(text.as_bytes(), &debs, &mut records).unwrap();
            assert!(records.is_empty());
        }
        official_records(row(path, 100).as_bytes(), &debs, &mut records).unwrap();
        assert_eq!(records.get(path), Some(&sha));
    }
    #[test]
    fn exact_official_locale_plan() {
        let repo = "/var/tmp/lyra-locale-1234";
        let packs = vec!["language-pack-ru".into()];
        let row = |path: &str| format!("'file:{repo}/{path}' output.deb 100 SHA256:abc\n");
        let paths = [
            "pool/main/g/glibc/locales_2.39-0ubuntu8.9_all.deb",
            "pool/main/g/glibc/libc-l10n_2.39-0ubuntu8.9_all.deb",
            "pool/main/l/language-pack-ru/language-pack-ru_24.04+20260127_all.deb",
            "pool/main/l/language-pack-ru-base/language-pack-ru-base_24.04+20260127_all.deb",
        ];
        let text = paths.iter().map(|p| row(p)).collect::<String>();
        assert_eq!(
            plan_entries(&text, repo, Arch::Arm64, &packs)
                .unwrap()
                .len(),
            4
        );
        for bad in [
            "pool/main/g/glibc/libc6_2.39_arm64.deb",
            "pool/main/l/language-pack-fr/language-pack-fr_1_all.deb",
            "pool/main/g/glibc/../../locales_1_all.deb",
            "pool/main/g/glibc/locales_1_amd64.deb",
            "pool/main/g/glibc/locales_1%2F_all.deb",
            "pool/universe/g/glibc/locales_1_all.deb",
            "pool/main/x/evil/locales_1_all.deb",
        ] {
            assert!(
                plan_entries(&row(bad), repo, Arch::Arm64, &packs).is_err(),
                "{bad}"
            );
        }
        assert!(plan_entries(
            "'https://example.test/x.deb' x.deb 12 SHA256:x",
            repo,
            Arch::Arm64,
            &packs
        )
        .is_err());
        assert_eq!(language_pack("ru_RU").as_deref(), Some("language-pack-ru"));
        assert_eq!(language_pack("en_US"), None);
        let escaped = row("pool/main/l/language-pack-ru/language-pack-ru_24.04%2b20260127_all.deb");
        assert_eq!(
            plan_entries(&escaped, repo, Arch::Arm64, &packs).unwrap()[0].path,
            "pool/main/l/language-pack-ru/language-pack-ru_24.04+20260127_all.deb"
        );
        assert!(libc_version("2.39-0ubuntu8.14").is_ok());
        assert!(libc_version("2.39-0ubuntu8;echo x").is_err());
    }
}
