//! Publish the native Runtime entrypoints and their exact v3 bundle as one
//! private directory. The trusted scripts bind both the first executable
//! (before exec) and the separate manifest pin (checked by Rust). They are
//! outside the manifest to avoid a self-referential digest.
use super::*;
use std::ffi::OsString;

#[cfg(target_os = "macos")]
pub(crate) mod layout;

const LAUNCHERS: [&str; 2] = ["Lyra.command", "Lyra.sh"];

pub(super) fn script(package: &VerifiedBundle) -> String {
    let checksum = match package.target.platform {
        Platform::Darwin => "/usr/bin/env -i /usr/bin/shasum -a 256",
        Platform::Linux => "/usr/bin/sha256sum",
    };
    let executable = digest(&package.assets["native/lyra-runtime"].bytes);
    let pin = package.pin();
    let (auto_parse, auto_exec) = match package.target.platform {
        Platform::Darwin => (r#"case "$port" in --auto-update) ;; ''|*[!0-9]*|??????*) exit 64 ;; esac"#, r#"if [ "$port" = --auto-update ]; then
    case "$PWD" in */app) ;; *) exit 65 ;; esac
    root=${PWD%/app}
    [ "$LYRA_RUST_STATE" = "$root/state" ] || exit 65
    exec "$host" release-update auto "$root"
fi"#),
        Platform::Linux => (r#"case "$port" in ''|*[!0-9]*|??????*) exit 64 ;; esac"#, ""),
    };
    format!(
        r#"#!/bin/sh
set -eu
[ "$#" -le 1 ] || exit 64
: "${{LYRA_RUST_STATE:?Set LYRA_RUST_STATE to a private Rust Runtime directory}}"
port=${{1-8766}}
{auto_parse}
case "$0" in */*) base=${{0%/*}} ;; *) base=. ;; esac
CDPATH='' cd -P -- "${{base:-/}}"
bundle="$PWD/bundle"
host="$bundle/native/lyra-runtime"
[ ! -L "$bundle" ] && [ ! -L "$bundle/native" ] && [ ! -L "$host" ] &&
    [ -f "$host" ] && [ -x "$host" ] || exit 65
sum=$({checksum} < "$host")
[ "${{sum%% *}}" = "{executable}" ] || exit 65
{auto_exec}
exec "$host" launch "$bundle" '{pin}' "$LYRA_RUST_STATE" "$port"
"#
    )
}

// Never fall back to ordinary rename: even an empty directory belonging to
// another invocation must survive a concurrent publisher.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn publish_once(parent: &File, stage: &OsStr, dest: &OsStr) -> io::Result<()> {
    let fd = parent.as_raw_fd();
    let from = CString::new(stage.as_bytes()).map_err(|_| invalid())?;
    let to = CString::new(dest.as_bytes()).map_err(|_| invalid())?;
    #[cfg(target_os = "macos")]
    let result =
        unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            fd,
            from.as_ptr(),
            fd,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn publish_once(_: &File, _: &OsStr, _: &OsStr) -> io::Result<()> {
    Err(invalid())
}

fn still_pinned(dir: &Tree) -> io::Result<bool> {
    Ok(same(
        &dir.fd.metadata()?,
        &root_file(&dir.path)?.metadata()?,
    ))
}

fn write_launcher(stage: &Tree, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut f = openat(
        &stage.fd,
        OsStr::new(name),
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
    )?;
    f.write_all(bytes)?;
    f.set_permissions(fs::Permissions::from_mode(0o700))?;
    f.sync_all()?;
    if stage.read(name, bytes.len(), Some(0o700))?.bytes != bytes {
        return Err(invalid());
    }
    Ok(())
}

fn distribution_launchers(stage: &Tree, package: &VerifiedBundle) -> io::Result<()> {
    let bytes = script(package).into_bytes();
    for name in LAUNCHERS {
        write_launcher(stage, name, &bytes)?;
    }
    let names = ["bundle", LAUNCHERS[0], LAUNCHERS[1]].map(String::from);
    stage.check(&Layout::from([(PathBuf::new(), BTreeSet::from(names))]))?;
    stage.fd.sync_all()
}

fn populate(input: &Path, stage: &Tree, target: Target) -> io::Result<String> {
    let bundle = stage.path.join("bundle");
    let pin = build_kind(input, &bundle, target, false, false, false, true)?;
    let package = VerifiedBundle::verify_local(&bundle, &pin, target)?;
    package.verify_current_executable()?;
    distribution_launchers(stage, &package)?;
    Ok(pin)
}

fn build(input: &Path, output: &Path) -> io::Result<String> {
    let target = Target::current()?;
    let parent = Tree::open(output.parent().ok_or_else(invalid)?)?;
    let dest = output.file_name().ok_or_else(invalid)?;
    if parent.path.join(dest).as_os_str() != output.as_os_str()
        || crate::state::overlap(input, output).map_err(|_| invalid())?
    {
        return Err(invalid());
    }
    match fs::symlink_metadata(output) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(invalid()),
    }
    let mut nonce = [0; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| invalid())?;
    let name = OsString::from(format!(".lyra-stage-{}", crate::hex(&nonce)));
    mkdirat(&parent.fd, &name)?;
    let stage = Tree {
        path: parent.path.join(&name),
        fd: openat(&parent.fd, &name, libc::O_RDONLY | libc::O_DIRECTORY)?,
    };
    let result = (|| {
        if !still_pinned(&stage)? {
            return Err(invalid());
        }
        let pin = populate(input, &stage, target)?;
        if !still_pinned(&parent)? || !still_pinned(&stage)? {
            return Err(invalid());
        }
        publish_once(&parent.fd, &name, dest)?;
        Ok(pin)
    })();
    if result.is_err() && still_pinned(&parent)? && still_pinned(&stage)? {
        fs::remove_dir_all(&stage.path)?;
    }
    parent.fd.sync_all()?;
    result
}

pub(crate) fn build_cli(args: Vec<OsString>) -> crate::error::Result<()> {
    let [input, output] = args.as_slice() else {
        return Err(crate::error::Error::Invalid);
    };
    let pin = build(Path::new(input), Path::new(output))?;
    println!("{pin}");
    Ok(())
}
