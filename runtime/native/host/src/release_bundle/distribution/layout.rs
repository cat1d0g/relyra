//! Fresh macOS install into one explicitly selected private directory. Keep
//! owner state separate from distributable code: its roster and inode-bound
//! recovery markers are unchanged. No migration or existing-root replacement.
use super::*;

// The convenience wrapper selects the install's own state and temporary paths;
// it does not bypass the sealed app launcher or the native owner admission.
const LAUNCH: &[u8] = br#"#!/bin/bash
set -eu
[ "$#" -le 1 ] || exit 64
case "$0" in /*) entry=$0 ;; *) entry=$PWD/$0 ;; esac
[ ! -L "$entry" ] && [ -f "$entry" ] || exit 65
root=$(CDPATH='' cd -P -- "${entry%/*}" && pwd -P)
entry="$root/${entry##*/}"
uid=$(/usr/bin/id -u)
identity() { /usr/bin/stat -f '%u:%Lp' "$1"; }
private() {
    [ ! -L "$1" ] && [ -d "$1" ] &&
    [ "$(identity "$1")" = "$uid:700" ] &&
    [ "$(CDPATH='' cd -P -- "$1" && pwd -P)" = "$1" ]
}
private "$root" || exit 65
volume=$(/usr/bin/stat -f '%d' "$root")
for part in app state temp; do
    private "$root/$part" || exit 65
    [ "$(/usr/bin/stat -f '%d' "$root/$part")" = "$volume" ] || exit 65
done
[ "$(identity "$entry")" = "$uid:700" ] || exit 65
[ ! -L "$root/app/Lyra.sh" ] && [ -f "$root/app/Lyra.sh" ] &&
    [ "$(identity "$root/app/Lyra.sh")" = "$uid:700" ] || exit 65
export LYRA_RUST_STATE="$root/state"
export TMPDIR="$root/temp"
# Auto mode does nothing before explicit trust enrollment and opt-in. The
# sealed launcher verifies the running updater executable before invoking it.
# Recover a previous interrupted run before attempting an update.
if [ ! -e "$root/state/.runtime-cleanup-required" ] && [ ! -L "$root/state/.runtime-cleanup-required" ]; then
    "$root/app/Lyra.sh" --auto-update >&2
fi
# Revalidate the app and launcher after a potential atomic exchange.
private "$root/app" || exit 65
[ "$(/usr/bin/stat -f '%d' "$root/app")" = "$volume" ] || exit 65
[ ! -L "$root/app/Lyra.sh" ] && [ -f "$root/app/Lyra.sh" ] &&
    [ "$(identity "$root/app/Lyra.sh")" = "$uid:700" ] || exit 65
open_owner_url() {
    local line pattern
    pattern='^Lyra Runtime: (http://127[.]0[.]0[.]1:[0-9]{1,5})#owner=([a-f0-9]{64})$'
    while IFS= read -r line || [ -n "$line" ]; do
        if [[ "$line" =~ $pattern ]]; then
            if [[ "${RELYRA_SHOW_OWNER_LINK:-0}" == 1 ]]; then
                printf '%s\n' "$line"
                continue
            fi
            local address="${BASH_REMATCH[1]}" owner="${BASH_REMATCH[2]}"
            printf 'relyra: %s\n' "$address"
            if ! printf 'open location "%s#owner=%s"\n' "$address" "$owner" | /usr/bin/osascript - >/dev/null 2>&1; then
                printf '%s\n' 'Could not open browser automatically. Restart relyra.' >&2
            fi
        else
            printf '%s\n' "$line"
        fi
    done
}
exec "$root/app/Lyra.sh" "$@" > >(open_owner_url)
"#;

const MARKER: &str = ".relyra-layout-v1";
const MARKER_BYTES: &[u8] = b"relyra-layout-v1\n";

// The native owner derives this from its already verified launch paths, never
// from environment variables, paths provided by an agent, or a marker alone.
// A recognized layout must remain private and inode-bound during the run.
pub(crate) struct LayoutScope {
    root: Tree,
    marker: Metadata,
    state: Metadata,
    temp: Metadata,
}
impl LayoutScope {
    pub(crate) fn detect(state: &Path, source: &Path) -> io::Result<Option<Self>> {
        let Some(root) = state.parent() else {
            return Ok(None);
        };
        let source_matches = state == root.join("state") && source == root.join("app/bundle");
        let marker_exists = match fs::symlink_metadata(root.join(MARKER)) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if !source_matches && !(marker_exists && state == root.join("state")) {
            return Ok(None);
        }
        if !source_matches {
            return Err(invalid());
        }
        let tree = Tree::open(root)?;
        // Both children and the package's parent must be real owner-private
        // directories on the same filesystem, not aliases or mounted trees.
        let state_dir = Tree::open(state)?;
        let app = Tree::open(&root.join("app"))?;
        let bundle = Tree::open(source)?;
        let temp = Tree::open(&root.join("temp"))?;
        let volume = tree.fd.metadata()?.dev();
        for part in [&state_dir, &app, &bundle, &temp] {
            if part.fd.metadata()?.dev() != volume {
                return Err(invalid());
            }
        }
        let marker = tree.read(MARKER, MARKER_BYTES.len(), Some(0o600))?;
        if marker.bytes != MARKER_BYTES {
            return Err(invalid());
        }
        let marker_meta = fs::symlink_metadata(root.join(MARKER))?;
        if marker_meta.dev() != volume || marker_meta.nlink() != 1 {
            return Err(invalid());
        }
        let result = Self {
            root: tree,
            marker: marker_meta,
            state: state_dir.fd.metadata()?,
            temp: temp.fd.metadata()?,
        };
        result.verify()?;
        Ok(Some(result))
    }
    pub(crate) fn path(&self) -> &Path {
        &self.root.path
    }
    pub(crate) fn verify(&self) -> io::Result<()> {
        if !still_pinned(&self.root)?
            || !same(
                &self.marker,
                &fs::symlink_metadata(self.root.path.join(MARKER))?,
            )
            || !same(
                &self.state,
                &root_file(&self.root.path.join("state"))?.metadata()?,
            )
            || !same(
                &self.temp,
                &root_file(&self.root.path.join("temp"))?.metadata()?,
            )
            || self
                .root
                .read(MARKER, MARKER_BYTES.len(), Some(0o600))?
                .bytes
                != MARKER_BYTES
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn parent_file(path: &Path) -> io::Result<File> {
    if !path.is_absolute() || path.canonicalize()? != path {
        return Err(invalid());
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = f.metadata()?;
    // Ordinary macOS home directories may be group-readable. They must
    // nevertheless belong to the owner and not be writable by other users.
    if !meta.is_dir()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o022 != 0
        || !same(&meta, &fs::symlink_metadata(path)?)
    {
        return Err(invalid());
    }
    Ok(f)
}

fn child(stage: &Tree, name: &str) -> io::Result<Tree> {
    mkdirat(&stage.fd, OsStr::new(name))?;
    let tree = Tree::open(&stage.path.join(name))?;
    if tree.fd.metadata()?.dev() != stage.fd.metadata()?.dev() {
        return Err(invalid());
    }
    Ok(tree)
}

fn install(input: &Path, pin: &str, root: &Path) -> io::Result<()> {
    let parent_path = root.parent().ok_or_else(invalid)?;
    let parent = parent_file(parent_path)?;
    let dest = root.file_name().ok_or_else(invalid)?;
    if parent_path.join(dest).as_os_str() != root.as_os_str()
        || crate::state::overlap(input, root).map_err(|_| invalid())?
    {
        return Err(invalid());
    }
    match fs::symlink_metadata(root) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(invalid()),
    }
    let package = VerifiedBundle::verify_local(input, pin, Target::current()?)?;
    package.verify_current_executable()?;
    let parent_id = parent.metadata()?;
    let mut nonce = [0; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| invalid())?;
    let name = OsString::from(format!(".relyra-install-{}", crate::hex(&nonce)));
    mkdirat(&parent, &name)?;
    let stage = Tree {
        path: parent_path.join(&name),
        fd: openat(&parent, &name, libc::O_RDONLY | libc::O_DIRECTORY)?,
    };
    let parent_pinned =
        || -> io::Result<bool> { Ok(same(&parent_id, &parent_file(parent_path)?.metadata()?)) };
    let result = (|| {
        if !parent_pinned()?
            || !still_pinned(&stage)?
            || stage.fd.metadata()?.dev() != parent_id.dev()
        {
            return Err(invalid());
        }
        let app = child(&stage, "app")?;
        let state = child(&stage, "state")?;
        let temp = child(&stage, "temp")?;
        package.materialize(&app.path.join("bundle"))?;
        distribution_launchers(&app, &package)?;
        write_launcher(&stage, "relyra.command", LAUNCH)?;
        let mut marker = openat(
            &stage.fd,
            OsStr::new(MARKER),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        marker.set_permissions(fs::Permissions::from_mode(0o600))?;
        marker.write_all(MARKER_BYTES)?;
        marker.sync_all()?;
        stage.check(&Layout::from([
            (
                PathBuf::new(),
                BTreeSet::from(
                    ["app", "state", "temp", "relyra.command", MARKER].map(String::from),
                ),
            ),
            (PathBuf::from("state"), BTreeSet::new()),
            (PathBuf::from("temp"), BTreeSet::new()),
        ]))?;
        for tree in [&stage, &app, &state, &temp] {
            if !still_pinned(tree)? || tree.fd.metadata()?.dev() != parent_id.dev() {
                return Err(invalid());
            }
            tree.fd.sync_all()?;
        }
        if !parent_pinned()? {
            return Err(invalid());
        }
        publish_once(&parent, &name, dest)
    })();
    if result.is_err() && parent_pinned()? && still_pinned(&stage)? {
        fs::remove_dir_all(&stage.path)?;
    }
    parent.sync_all()?;
    result
}

pub(crate) fn install_cli(args: Vec<OsString>) -> crate::error::Result<()> {
    let [input, pin, root] = args.as_slice() else {
        return Err(crate::error::Error::Invalid);
    };
    let pin = pin.to_str().ok_or(crate::error::Error::Invalid)?;
    install(Path::new(input), pin, Path::new(root))?;
    println!("relyra installed; start with relyra.command");
    Ok(())
}
