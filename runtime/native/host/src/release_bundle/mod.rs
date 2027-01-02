//! Explicit reviewed release artifact bundle. No source tree copy, cargo,
//! state access, network, guest action, or runtime download.
pub(crate) mod distribution;
pub(crate) mod guest_pack;
pub(crate) mod paseo_pack;
pub(crate) mod netro_pack;

pub(crate) mod relay;
#[cfg(target_os = "macos")]
pub(crate) mod update;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CString, OsStr},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
};
const MANIFEST: &str = "bundle.json";
const RELAY_RECEIPT: &str = "native/mounts-receipt.json";
const MAX_TOTAL: usize = 96 * 1024 * 1024;
fn invalid() -> io::Error {
    io::Error::other("Invalid or unreviewed native runtime bundle")
}
fn digest(bytes: &[u8]) -> String {
    crate::hex(&Sha256::digest(bytes))
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}
fn exact(a: &Metadata, b: &Metadata) -> bool {
    same(a, b)
        && a.len() == b.len()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.nlink() == b.nlink()
        && (a.mtime(), a.mtime_nsec(), a.ctime(), a.ctime_nsec())
            == (b.mtime(), b.mtime_nsec(), b.ctime(), b.ctime_nsec())
}
fn private_dir(m: &Metadata) -> bool {
    m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o7777 == 0o700
}
fn regular(m: &Metadata) -> bool {
    m.is_file() && m.uid() == unsafe { libc::getuid() } && m.nlink() == 1 && m.mode() & 0o7022 == 0
}
fn openat(dir: &File, name: &OsStr, flags: i32) -> io::Result<File> {
    let s = CString::new(name.as_bytes()).map_err(|_| invalid())?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            s.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
fn mkdirat(dir: &File, name: &OsStr) -> io::Result<()> {
    let s = CString::new(name.as_bytes()).map_err(|_| invalid())?;
    if unsafe { libc::mkdirat(dir.as_raw_fd(), s.as_ptr(), 0o700) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn root_file(path: &Path) -> io::Result<File> {
    if path.canonicalize()? != path {
        return Err(invalid());
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    if !private_dir(&f.metadata()?) || !same(&f.metadata()?, &fs::symlink_metadata(path)?) {
        return Err(invalid());
    }
    Ok(f)
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Arch {
    Arm64,
    X64,
}
impl Arch {
    fn machine(self) -> u16 {
        match self {
            Self::Arm64 => 183,
            Self::X64 => 62,
        }
    }
    fn guest(self) -> &'static str {
        match self {
            Self::Arm64 => "aarch64",
            Self::X64 => "x86_64",
        }
    }
    fn current() -> io::Result<Self> {
        match std::env::consts::ARCH {
            "aarch64" => Ok(Self::Arm64),
            "x86_64" => Ok(Self::X64),
            _ => Err(invalid()),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    Darwin,
    Linux,
}
impl Platform {
    fn current() -> io::Result<Self> {
        match std::env::consts::OS {
            "macos" => Ok(Self::Darwin),
            "linux" => Ok(Self::Linux),
            _ => Err(invalid()),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Darwin => "macos",
            Self::Linux => "linux",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    platform: Platform,
    arch: Arch,
}
impl Target {
    pub(crate) fn current() -> io::Result<Self> {
        Ok(Self {
            platform: Platform::current()?,
            arch: Arch::current()?,
        })
    }
    fn id(self) -> String {
        format!("{}-{}", self.platform.name(), self.arch.guest())
    }
    fn relay(self) -> String {
        format!("guest/relay-bin/{}/lyra-mounts", self.arch.guest())
    }
    fn status_filter(self) -> String {
        format!("guest/relay-bin/{}/lyra-status-filter", self.arch.guest())
    }
    fn dispatch(self) -> String {
        format!("guest/relay-bin/{}/lyra-dispatch", self.arch.guest())
    }
}
fn le32(b: &[u8], i: usize) -> io::Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(i..i + 4).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn elf(data: &[u8], arch: Arch, guest: bool) -> io::Result<()> {
    use lyra_runtime_core::elf::{validate, Role};
    let role = if guest {
        Role::GuestRelease
    } else {
        Role::HostRelease
    };
    validate(data, arch.machine(), role).map_err(|_| invalid())
}
fn host(data: &[u8], target: Target) -> io::Result<()> {
    match target.platform {
        Platform::Linux => elf(data, target.arch, false),
        Platform::Darwin => {
            let cpu = match target.arch {
                Arch::Arm64 => 0x0100000c,
                Arch::X64 => 0x01000007,
            };
            if data.len() < 32
                || le32(data, 0)? != 0xfeedfacf
                || le32(data, 4)? != cpu
                || le32(data, 12)? != 2
            {
                return Err(invalid());
            }
            let commands = le32(data, 16)? as usize;
            let size = le32(data, 20)? as usize;
            if commands == 0
                || commands > 4096
                || size < commands * 8
                || size.checked_add(32).is_none_or(|n| n > data.len())
            {
                return Err(invalid());
            }
            let mut off = 32;
            for _ in 0..commands {
                let len = le32(data, off + 4)? as usize;
                if len < 8
                    || !len.is_multiple_of(8)
                    || off.checked_add(len).is_none_or(|v| v > 32 + size)
                {
                    return Err(invalid());
                }
                off += len;
            }
            if off != 32 + size {
                return Err(invalid());
            }
            Ok(())
        }
    }
}
#[derive(Clone, Copy)]
enum Kind {
    Host,
    Guest,
    Text,
    Receipt,
}
#[derive(Clone)]
struct Spec {
    path: String,
    mode: u32,
    max: usize,
    kind: Kind,
}
fn spec(path: impl Into<String>, mode: u32, max: usize, kind: Kind) -> Spec {
    Spec {
        path: path.into(),
        mode,
        max,
        kind,
    }
}
#[cfg(test)]
fn specs(target: Target, gateway: bool, receipt: bool) -> Vec<Spec> {
    specs_full(target, gateway, false, false, receipt)
}
fn specs_full(
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
    receipt: bool,
) -> Vec<Spec> {
    let mut entries = vec![
        spec("native/lyra-runtime", 0o700, 32 * 1024 * 1024, Kind::Host),
        spec(target.relay(), 0o700, 2 * 1024 * 1024, Kind::Guest),
        spec(target.dispatch(), 0o700, 2 * 1024 * 1024, Kind::Guest),
    ];
    for path in [
        "ui/index.html",
        "ui/app.js",
        "ui/style.css",
        "ui/vendor/addon-fit.js",
        "ui/vendor/addon-fit.LICENSE",
        "ui/vendor/xterm.js",
        "ui/vendor/xterm.css",
        "ui/vendor/xterm.LICENSE",
    ] {
        entries.push(spec(path, 0o600, 2 * 1024 * 1024, Kind::Text));
    }
    if receipt {
        entries.push(spec(RELAY_RECEIPT, 0o600, 4 * 1024 * 1024, Kind::Receipt));
    }
    if gateway {
        entries.push(spec(
            "gateway/lyra-gateway",
            0o700,
            32 * 1024 * 1024,
            Kind::Host,
        ));
        for file in ["gateway/main.go", "gateway/go.mod", "gateway/go.sum"] {
            entries.push(spec(file, 0o600, 1024 * 1024, Kind::Text));
        }
    }
    if shell {
        entries.push(spec(
            "native/lyra-shell-host",
            0o700,
            16 * 1024 * 1024,
            Kind::Host,
        ));
    }
    if status {
        entries.push(spec(
            target.status_filter(),
            0o700,
            2 * 1024 * 1024,
            Kind::Guest,
        ));
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}
fn role_specs(
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
    receipt: bool,
    local: bool,
) -> Vec<Spec> {
    let mut list = specs_full(target, gateway, shell, status, receipt);
    if local {
        list.retain(|s| s.path != target.dispatch());
    }
    list
}
type Layout = BTreeMap<PathBuf, BTreeSet<String>>;
fn layout(specs: &[Spec], manifest: bool) -> Layout {
    path_layout(specs.iter().map(|s| s.path.as_str()).chain(manifest.then_some(MANIFEST)))
}
fn path_layout<'a>(paths: impl Iterator<Item = &'a str>) -> Layout {
    let mut l = Layout::new();
    for path in paths {
        let mut dir = PathBuf::new();
        for n in path.split('/') {
            l.entry(dir.clone()).or_default().insert(n.into());
            dir.push(n);
        }
    }
    l
}
/// Every lookup is relative to the already pinned directory; reject all
/// extras, aliases/noncanonical names, directory symlinks, file hardlinks.
struct Tree {
    path: PathBuf,
    fd: File,
}
impl Tree {
    fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_owned(),
            fd: root_file(path)?,
        })
    }
    fn dir(&self, relative: &Path) -> io::Result<File> {
        let mut f = self.fd.try_clone()?;
        for component in relative.components() {
            let std::path::Component::Normal(name) = component else {
                return Err(invalid());
            };
            f = openat(&f, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            if !private_dir(&f.metadata()?) {
                return Err(invalid());
            }
        }
        Ok(f)
    }
    fn check(&self, l: &Layout) -> io::Result<()> {
        for (dir, expected) in l {
            let fd = self.dir(dir)?;
            let p = self.path.join(dir);
            let before = fd.metadata()?;
            if !same(&before, &fs::symlink_metadata(&p)?) || p.canonicalize()? != p {
                return Err(invalid());
            }
            let names = fs::read_dir(&p)?
                .map(|e| e?.file_name().into_string().map_err(|_| invalid()))
                .collect::<io::Result<BTreeSet<_>>>()?;
            if &names != expected
                || !exact(&before, &fd.metadata()?)
                || !same(&before, &fs::symlink_metadata(&p)?)
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn read(&self, relative: &str, max: usize, expected_mode: Option<u32>) -> io::Result<Asset> {
        let p = Path::new(relative);
        let parent = self.dir(p.parent().ok_or_else(invalid)?)?;
        let name = p.file_name().ok_or_else(invalid)?;
        read_asset_at(&parent, name, max, expected_mode).map(|(asset, _)| asset)
    }
}
/// One bounded descriptor-pinned reader for prepared and direct inputs.
fn read_asset_at(
    parent: &File,
    name: &OsStr,
    max: usize,
    expected_mode: Option<u32>,
) -> io::Result<(Asset, Metadata)> {
    read_asset_inner(parent, name, max, expected_mode, false)
}
fn read_asset_inner(
    parent: &File,
    name: &OsStr,
    max: usize,
    expected_mode: Option<u32>,
    allow_empty: bool,
) -> io::Result<(Asset, Metadata)> {
    let mut f = openat(parent, name, libc::O_RDONLY | libc::O_NONBLOCK)?;
    let before = f.metadata()?;
    if !regular(&before)
        || (!allow_empty && before.len() == 0)
        || before.len() > max as u64
        || expected_mode.is_some_and(|m| before.mode() & 0o7777 != m)
    {
        return Err(invalid());
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut f).take(max as u64 + 1).read_to_end(&mut bytes)?;
    let after = f.metadata()?;
    let current = openat(parent, name, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?;
    if bytes.len() as u64 != before.len() || !exact(&before, &after) || !exact(&before, &current) {
        return Err(invalid());
    }
    Ok((
        Asset {
            bytes,
            mtime: Time {
                sec: before.mtime(),
                nsec: before.mtime_nsec(),
            },
        },
        before,
    ))
}
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Time {
    sec: i64,
    nsec: i64,
}
impl Time {
    fn valid(self) -> bool {
        self.sec >= 0 && (0..1_000_000_000).contains(&self.nsec)
    }
    fn apply(self, f: &File) -> io::Result<()> {
        if !self.valid() {
            return Err(invalid());
        }
        let t = libc::timespec {
            tv_sec: self.sec as _,
            tv_nsec: self.nsec as _,
        };
        let both = [t, t];
        if unsafe { libc::futimens(f.as_raw_fd(), both.as_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
struct Asset {
    bytes: Vec<u8>,
    mtime: Time,
}
#[derive(Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    mode: u32,
    size: u64,
    sha256: String,
    mtime: Time,
}
#[derive(Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    target: String,
    guest_arch: String,
    gateway: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    shell: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    status_fixture: bool,
    entries: Vec<Entry>,
}
fn is_false(value: &bool) -> bool {
    !*value
}
fn entry(s: &Spec, a: &Asset) -> Entry {
    Entry {
        path: s.path.clone(),
        mode: s.mode,
        size: a.bytes.len() as u64,
        sha256: digest(&a.bytes),
        mtime: a.mtime,
    }
}
fn validate_asset(a: &Asset, s: &Spec, target: Target) -> io::Result<()> {
    if a.bytes.is_empty() || a.bytes.len() > s.max || !a.mtime.valid() {
        return Err(invalid());
    }
    match s.kind {
        Kind::Host => host(&a.bytes, target),
        Kind::Guest => elf(&a.bytes, target.arch, true),
        Kind::Text => {
            if std::str::from_utf8(&a.bytes).is_ok() && !a.bytes.contains(&0) {
                Ok(())
            } else {
                Err(invalid())
            }
        }
        Kind::Receipt => Ok(()),
    }
}
fn validate_all(
    assets: &BTreeMap<String, Asset>,
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
    has_receipt: bool,
    local: bool,
) -> io::Result<()> {
    let mut total = 0usize;
    for s in role_specs(target, gateway, shell, status, has_receipt, local) {
        let a = assets.get(&s.path).ok_or_else(invalid)?;
        total = total.checked_add(a.bytes.len()).ok_or_else(invalid)?;
        if total > MAX_TOTAL {
            return Err(invalid());
        }
        validate_asset(a, &s, target)?;
    }
    if gateway {
        let stamp = assets["gateway/lyra-gateway"].mtime;
        for path in ["gateway/main.go", "gateway/go.mod", "gateway/go.sum"] {
            if assets[path].mtime > stamp {
                return Err(invalid());
            }
        }
    }
    if has_receipt {
        relay::verify(&assets[&target.relay()].bytes, &assets[RELAY_RECEIPT].bytes)?;
    }
    Ok(())
}
/// Only a supplied trusted manifest SHA256 qualifies as a verified release.
/// A self-consistent manifest with substituted content is not authority.
pub(crate) struct VerifiedBundle {
    manifest: Manifest,
    bytes: Vec<u8>,
    assets: BTreeMap<String, Asset>,
    target: Target,
}
/// Only obtainable from an exact externally pinned, reviewed static guest
/// ELF bundle asset. No request path, executable, seed JSON or manifest pin
/// is accepted by the fixture seed builder itself.
pub(crate) struct ReviewedStatusFilter {
    encoded: String,
    digest: [u8; 32],
    arch: Arch,
}
impl ReviewedStatusFilter {
    pub(crate) fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub(crate) fn guest_arch(&self) -> &'static str {
        self.arch.guest()
    }
    pub(crate) fn seed_write(&self) -> serde_json::Value {
        serde_json::json!({"path":"/usr/local/sbin/lyra-status-filter-fixture","permissions":"0755","owner":"root:root","encoding":"gzip+b64","content":self.encoded})
    }
}
impl VerifiedBundle {
    #[cfg(test)]
    pub(crate) fn verify(
        path: &Path,
        pin: &str,
        target: Target,
        require_gateway: bool,
    ) -> io::Result<Self> {
        Self::verify_kind(path, pin, target, require_gateway, false)
    }
    pub(crate) fn verify_local(path: &Path, pin: &str, target: Target) -> io::Result<Self> {
        Self::verify_kind(path, pin, target, false, true)
    }
    fn verify_kind(
        path: &Path,
        pin: &str,
        target: Target,
        require_gateway: bool,
        local: bool,
    ) -> io::Result<Self> {
        if pin.len() != 64
            || !pin
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(invalid());
        }
        let tree = Tree::open(path)?;
        let raw = tree.read(MANIFEST, 64 * 1024, Some(0o600))?.bytes;
        if digest(&raw) != pin {
            return Err(invalid());
        }
        let value = crate::strict_json::parse(&raw).map_err(|_| invalid())?;
        let m: Manifest = serde_json::from_value(value).map_err(|_| invalid())?;
        if m.version != if local { 3 } else { 1 }
            || (local && (m.gateway || m.shell || m.status_fixture))
            || m.target != target.id()
            || m.guest_arch != target.arch.guest()
            || (require_gateway && !m.gateway)
            || (m.shell && (!m.gateway || target.platform != Platform::Darwin))
            || (m.status_fixture && (m.gateway || m.shell))
        {
            return Err(invalid());
        }
        let list = role_specs(target, m.gateway, m.shell, m.status_fixture, true, local);
        if m.entries.len() != list.len() {
            return Err(invalid());
        }
        let l = layout(&list, true);
        tree.check(&l)?;
        let mut assets = BTreeMap::new();
        for (s, e) in list.iter().zip(&m.entries) {
            let data = tree.read(&s.path, s.max, Some(s.mode))?;
            if &entry(s, &data) != e {
                return Err(invalid());
            }
            assets.insert(s.path.clone(), data);
        }
        tree.check(&l)?;
        let now = tree.read(MANIFEST, 64 * 1024, Some(0o600))?.bytes;
        if now != raw {
            return Err(invalid());
        }
        validate_all(
            &assets,
            target,
            m.gateway,
            m.shell,
            m.status_fixture,
            true,
            local,
        )?;
        Ok(Self {
            manifest: m,
            bytes: raw,
            assets,
            target,
        })
    }
    pub(crate) fn pin(&self) -> String {
        digest(&self.bytes)
    }
    pub(crate) fn has_shell(&self) -> bool {
        self.manifest.shell
    }
    pub(crate) fn has_status_filter(&self) -> bool {
        self.manifest.status_fixture
    }
    pub(crate) fn status_filter_asset(&self) -> io::Result<Option<ReviewedStatusFilter>> {
        if !self.has_status_filter() {
            return Ok(None);
        }
        let raw = &self
            .assets
            .get(&self.target.status_filter())
            .ok_or_else(invalid)?
            .bytes;
        Ok(Some(ReviewedStatusFilter {
            encoded: relay::encoded(raw)?,
            digest: Sha256::digest(raw).into(),
            arch: self.target.arch,
        }))
    }
    pub(crate) fn shell_digest(&self) -> Option<[u8; 32]> {
        self.assets
            .get("native/lyra-shell-host")
            .map(|a| Sha256::digest(&a.bytes).into())
    }
    pub(crate) fn has_gateway(&self) -> bool {
        self.manifest.gateway
    }
    pub(crate) fn reviewed_mounts(&self) -> crate::error::Result<crate::owner::vm_pool::ReviewedRelay> {
        let target = lyra_runtime_core::HostTarget::current().map_err(crate::error::Error::Project)?;
        let asset = self.assets.get(&self.target.relay()).ok_or(crate::error::Error::Invalid)?;
        crate::owner::vm_pool::ReviewedRelay::from_asset(&asset.bytes, &target)
    }
    pub(crate) fn verify_current_executable(&self) -> io::Result<()> {
        let path = std::env::current_exe()?.canonicalize()?;
        let mut f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)?;
        let before = f.metadata()?;
        let expected = &self.assets["native/lyra-runtime"].bytes;
        if !regular(&before)
            || before.mode() & 0o100 == 0
            || before.len() != expected.len() as u64
            || !same(&before, &fs::symlink_metadata(&path)?)
        {
            return Err(invalid());
        }
        let mut bytes = Vec::with_capacity(expected.len());
        (&mut f)
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes != *expected
            || !exact(&before, &f.metadata()?)
            || !exact(&before, &fs::symlink_metadata(path)?)
        {
            return Err(invalid());
        }
        Ok(())
    }
    /// Called only from the disposable fixture launcher under its exact
    /// supervisor lock. The supplied descriptor is the checked cache/bin
    /// directory; never replace an existing executable.
    pub(crate) fn place_gateway(&self, dir: &File) -> io::Result<()> {
        if !self.has_gateway() || !private_dir(&dir.metadata()?) {
            return Err(invalid());
        }
        let asset = &self.assets["gateway/lyra-gateway"];
        let name = OsStr::new("lyra-gateway");
        let matches = |mut f: File| -> io::Result<()> {
            let before = f.metadata()?;
            if !regular(&before)
                || before.mode() & 0o7777 != 0o700
                || before.len() != asset.bytes.len() as u64
                || (before.mtime(), before.mtime_nsec()) != (asset.mtime.sec, asset.mtime.nsec)
            {
                return Err(invalid());
            }
            let mut raw = Vec::with_capacity(asset.bytes.len());
            (&mut f)
                .take(asset.bytes.len() as u64 + 1)
                .read_to_end(&mut raw)?;
            if raw != asset.bytes
                || !exact(&before, &f.metadata()?)
                || !exact(
                    &before,
                    &openat(dir, name, libc::O_RDONLY | libc::O_NONBLOCK)?.metadata()?,
                )
            {
                return Err(invalid());
            }
            Ok(())
        };
        match openat(dir, name, libc::O_RDONLY | libc::O_NONBLOCK) {
            Ok(f) => matches(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut f = openat(dir, name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
                f.set_permissions(fs::Permissions::from_mode(0o700))?;
                f.write_all(&asset.bytes)?;
                asset.mtime.apply(&f)?;
                f.sync_all()?;
                dir.sync_all()?;
                matches(openat(dir, name, libc::O_RDONLY | libc::O_NONBLOCK)?)
            }
            Err(e) => Err(e),
        }
    }
    /// Copy only verified snapshot bytes to a newly-created private output
    /// directory. No source or arbitrary caller paths survive into package.
    pub(crate) fn materialize(&self, output: &Path) -> io::Result<()> {
        let local = self.manifest.version == 3;
        let list = role_specs(
            self.target,
            self.manifest.gateway,
            self.manifest.shell,
            self.manifest.status_fixture,
            true,
            local,
        );
        publish(output, &self.assets, &self.bytes, &list)?;
        Self::verify_kind(
            output,
            &self.pin(),
            self.target,
            self.manifest.gateway,
            local,
        )?;
        Ok(())
    }
}
/// Build-time only: one exact private prepared input tree, not arbitrary
/// source checkout recursion. All input roles are fixed by platform/options.
#[cfg(test)]
pub(crate) fn build(
    input: &Path,
    output: &Path,
    target: Target,
    gateway: bool,
) -> io::Result<String> {
    build_full(input, output, target, gateway, false, false)
}
#[cfg(test)]
fn build_full(
    input: &Path,
    output: &Path,
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
) -> io::Result<String> {
    build_kind(input, output, target, gateway, shell, status, false)
}
fn build_kind(
    input: &Path,
    output: &Path,
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
    local: bool,
) -> io::Result<String> {
    if (local && (gateway || shell || status))
        || (shell && (!gateway || target.platform != Platform::Darwin))
        || (status && (gateway || shell))
    {
        return Err(invalid());
    }
    let tree = Tree::open(input)?;
    let list = role_specs(target, gateway, shell, status, false, local);
    let l = layout(&list, false);
    tree.check(&l)?;
    let mut assets = BTreeMap::new();
    for s in &list {
        let a = tree.read(&s.path, s.max, Some(s.mode))?;
        validate_asset(&a, s, target)?;
        assets.insert(s.path.clone(), a);
    }
    tree.check(&l)?;
    finish_kind(output, assets, target, gateway, shell, status, local)
}
/// Artifact validation, relay receipt, manifest, and publication stay shared.
fn finish_build(
    output: &Path,
    assets: BTreeMap<String, Asset>,
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
) -> io::Result<String> {
    finish_kind(output, assets, target, gateway, shell, status, false)
}
fn finish_kind(
    output: &Path,
    mut assets: BTreeMap<String, Asset>,
    target: Target,
    gateway: bool,
    shell: bool,
    status: bool,
    local: bool,
) -> io::Result<String> {
    if assets.len() != role_specs(target, gateway, shell, status, false, local).len() {
        return Err(invalid());
    }
    validate_all(&assets, target, gateway, shell, status, false, local)?;
    let raw = &assets[&target.relay()];
    let receipt = Asset {
        bytes: relay::receipt(&raw.bytes)?,
        mtime: raw.mtime,
    };
    assets.insert(RELAY_RECEIPT.into(), receipt);
    validate_all(&assets, target, gateway, shell, status, true, local)?;
    let list = role_specs(target, gateway, shell, status, true, local);
    let manifest = Manifest {
        version: if local { 3 } else { 1 },
        target: target.id(),
        guest_arch: target.arch.guest().into(),
        gateway,
        shell,
        status_fixture: status,
        entries: list.iter().map(|s| entry(s, &assets[&s.path])).collect(),
    };
    let raw = serde_json::to_vec(&manifest).map_err(|_| invalid())?;
    publish(output, &assets, &raw, &list)?;
    let pin = digest(&raw);
    VerifiedBundle::verify_kind(output, &pin, target, gateway, local)?;
    Ok(pin)
}
/// Manifest is written last. Existing directory never overwritten. Any
/// interruption before completion lacks the trusted receipt; fail closed.
fn publish(
    output: &Path,
    assets: &BTreeMap<String, Asset>,
    manifest: &[u8],
    list: &[Spec],
) -> io::Result<()> {
    let parent = output.parent().ok_or_else(invalid)?;
    let parent_fd = root_file(parent)?;
    let leaf = output
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|v| {
            !v.is_empty()
                && !v.starts_with('.')
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
        .ok_or_else(invalid)?;
    if parent.join(leaf) != output {
        return Err(invalid());
    }
    mkdirat(&parent_fd, OsStr::new(leaf))?;
    let root = openat(
        &parent_fd,
        OsStr::new(leaf),
        libc::O_RDONLY | libc::O_DIRECTORY,
    )?;
    if !private_dir(&root.metadata()?) || !same(&root.metadata()?, &fs::symlink_metadata(output)?) {
        return Err(invalid());
    }
    let result = (|| -> io::Result<()> {
        let l = layout(list, true);
        let tree = Tree {
            path: output.to_owned(),
            fd: root.try_clone()?,
        };
        for dir in l.keys().filter(|p| !p.as_os_str().is_empty()) {
            let d = tree.dir(dir.parent().ok_or_else(invalid)?)?;
            mkdirat(&d, dir.file_name().ok_or_else(invalid)?)?;
        }
        for s in list {
            let a = assets.get(&s.path).ok_or_else(invalid)?;
            let p = Path::new(&s.path);
            let d = tree.dir(p.parent().ok_or_else(invalid)?)?;
            let mut f = openat(
                &d,
                p.file_name().ok_or_else(invalid)?,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            )?;
            f.set_permissions(fs::Permissions::from_mode(s.mode))?;
            f.write_all(&a.bytes)?;
            a.mtime.apply(&f)?;
            f.sync_all()?;
        }
        for d in l.keys() {
            tree.dir(d)?.sync_all()?;
        }
        let mut f = openat(
            &root,
            OsStr::new(MANIFEST),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(manifest)?;
        f.sync_all()?;
        root.sync_all()?;
        parent_fd.sync_all()?;
        Ok(())
    })();
    if result.is_err()
        && same(&parent_fd.metadata()?, &fs::symlink_metadata(parent)?)
        && same(&root.metadata()?, &fs::symlink_metadata(output)?)
    {
        // No symlink follow; only the private directory just created.
        let _ = fs::remove_dir_all(output);
    }
    result
}
#[cfg(test)]
mod tests;

pub(crate) fn build_local_cli(args: Vec<std::ffi::OsString>) -> crate::error::Result<()> {
    use crate::error::Error;
    if args.len() != 2 {
        return Err(Error::Invalid);
    }
    let target = Target::current()?;
    let pin = build_kind(
        Path::new(&args[0]),
        Path::new(&args[1]),
        target,
        false,
        false,
        false,
        true,
    )?;
    VerifiedBundle::verify_local(Path::new(&args[1]), &pin, target)?.verify_current_executable()?;
    println!("{pin}");
    Ok(())
}
