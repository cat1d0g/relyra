//! Ordinary local patch review/apply against the two existing approved views.
//! No new visibility rules, identity substitutions, Git executor or writer.
//! The inherited controller has already authorized the exact child/parent
//! lineage and the matching owner approval. This transaction owns the same
//! commit lock from view creation through digest comparison and Git apply.
use super::{
    bytes, code, commit, component, invalid, make_share, missing, split, stat_at, Config,
    HostShare, Result,
};
use crate::git::{self, Repo};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::{c_char, OsStr},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    ptr,
};

const MAX_PATHS: usize = 128;
const MAX_NAMES: usize = 8192;
const MAX_EDIT_FILE: u64 = 8 * 1024 * 1024;
const MAX_PATCH: usize = 16 * 1024 * 1024;
const PREVIEW: usize = 12000;

fn git_error(code: i32) -> super::Error {
    invalid(match code {
        2 => "Checkout changed",
        3 => "Choose the repository root",
        4 => "No committed base",
        5 => "Parent has uncommitted changes; inherit the checkout or commit explicitly",
        6 => "Existing unregistered checkout; inspect it first",
        7 => "Executable Git filters require explicit setup",
        8 => "Patch too large",
        9 => "Conflict: parent files changed; review and resolve manually",
        _ => "Git operation failed; check the local repository",
    })
}
fn names(raw: &[u8]) -> Result<BTreeSet<String>> {
    raw.split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| {
            std::str::from_utf8(p)
                .map(str::to_owned)
                .map_err(|_| invalid("Changes include a filtered or invalid path"))
        })
        .collect()
}
fn visible(view: &mut HostShare, name: &str) -> Result<bool> {
    // Exact existing ordinary NativeShare.visible operation.
    view.rules.visible(name.as_bytes(), false)
}
fn supported(view: &HostShare, name: &str) -> Result<()> {
    // Same missing-file semantics as prior lstat after canonical path check.
    // Re-open approved root/parent components without following links.
    let (parent, leaf) = split(name.as_bytes());
    let fd = match view.root.directory(parent) {
        Ok(fd) => fd,
        Err(e) if missing(&e) => return Ok(()),
        Err(_) => return Err(invalid("Unsafe changed path")),
    };
    let st = match stat_at(fd.as_raw_fd(), &component(leaf)?) {
        Ok(st) => st,
        Err(e) if missing(&e) => return Ok(()),
        Err(_) => return Err(invalid("Unsafe changed path")),
    };
    if st.mode & 0o170000 == 0o120000 {
        return Err(invalid("Unsafe changed path"));
    }
    if st.version().is_none() || st.size > MAX_EDIT_FILE {
        return Err(invalid("Unsupported or large changed file"));
    }
    Ok(())
}
fn view_repo<'a>(config: &Config, root: &'a Path) -> Repo<'a> {
    Repo {
        path: root,
        dev: config.dev,
        ino: config.ino,
    }
}
unsafe fn transaction(
    source: &Config,
    target: &Config,
    base: &str,
    expected: Option<&str>,
    raw_patch: bool,
) -> Result<Vec<u8>> {
    // The FUSE mutation path shares this exact mutex. No borrowed Python
    // guard and no gap between preview/digest comparison/check/apply.
    if super::BORROWED_COMMIT.with(|slot| slot.get() != 0) {
        return Err(invalid("Git review requires its own commit lock"));
    }
    let _guard = commit()?;
    if source.preview != 0 || target.preview != 0 || raw_patch && expected.is_some() {
        return Err(invalid("Invalid worktree review"));
    }
    if expected.is_some() && target.writable != 1 {
        return Err(invalid("Read-only mount"));
    }
    let source_root = PathBuf::from(OsStr::from_bytes(bytes(source.root)?));
    let target_root = PathBuf::from(OsStr::from_bytes(bytes(target.root)?));
    let source_repo = view_repo(source, &source_root);
    let target_repo = view_repo(target, &target_root);
    // Match prior Git names collection and the exact native rule snapshots.
    let tracked = names(&git::changed_paths(&source_repo, base, true).map_err(git_error)?)?;
    let untracked = names(&git::changed_paths(&source_repo, base, false).map_err(git_error)?)?;
    let mut source_view = make_share(source)?;
    let mut target_view = make_share(target)?;
    let mut selected = tracked;
    for name in untracked {
        if visible(&mut source_view, &name)? && visible(&mut target_view, &name)? {
            selected.insert(name);
        }
    }
    if selected.len() > MAX_PATHS || selected.iter().map(|n| n.len()).sum::<usize>() > MAX_NAMES {
        return Err(invalid("Too many changed files; split the changes"));
    }
    for name in &selected {
        if !git::valid_name(name)
            || !visible(&mut source_view, name)?
            || !visible(&mut target_view, name)?
        {
            return Err(invalid("Changes include a filtered or invalid path"));
        }
        supported(&source_view, name)?;
        supported(&target_view, name)?;
    }
    let files: Vec<String> = selected.into_iter().collect();
    let patch = if files.is_empty() {
        Vec::new()
    } else {
        git::make_patch(&source_repo, base, files.join("\0").as_bytes()).map_err(git_error)?
    };
    if patch.len() > MAX_PATCH {
        return Err(invalid("Patch too large"));
    }
    if raw_patch {
        // Source-only compatibility fixture: exact patch bytes plus ordered
        // UTF-8 filenames in a bounded binary result, never applies.
        let names = serde_json::to_vec(&files).map_err(|_| invalid("Invalid patch names"))?;
        let mut out = (names.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(&names);
        out.extend_from_slice(&patch);
        return Ok(out);
    }
    let digest = format!("{:x}", Sha256::digest(&patch));
    if expected.is_some_and(|expected| expected != digest) {
        return Err(invalid("Child changes changed after approval"));
    }
    if !patch.is_empty() {
        // Reconfirm both exact approved identities, then the existing fixed
        // local Git check/apply. No index change or additional Git commands.
        source_view.root.open()?;
        target_view.root.open()?;
        git::apply(&target_repo, &patch, expected.is_some()).map_err(git_error)?;
    }
    let mut result =
        serde_json::json!({"digest":digest,"files":files,"applied":expected.is_some()});
    if expected.is_none() {
        let mut preview = String::from_utf8_lossy(&patch[..patch.len().min(PREVIEW)]).into_owned();
        if patch.len() > PREVIEW {
            preview.push_str("\n[Preview truncated; inspect full worktree diff before approving]")
        }
        result["preview"] = serde_json::Value::String(preview);
    }
    serde_json::to_vec(&result).map_err(|_| invalid("Invalid patch preview"))
}

#[no_mangle]
pub unsafe extern "C" fn lyra_share_worktree_review(
    source: &Config,
    target: &Config,
    base: *const c_char,
    expected: *const c_char,
    raw_patch: u8,
    out: &mut *mut u8,
    len: &mut usize,
) -> i32 {
    *out = ptr::null_mut();
    *len = 0;
    code((|| {
        if raw_patch > 1 {
            return Err(invalid("Invalid worktree review"));
        }
        let base = std::str::from_utf8(bytes(base)?).map_err(|_| invalid("Invalid base"))?;
        let expected = if expected.is_null() {
            None
        } else {
            Some(std::str::from_utf8(bytes(expected)?).map_err(|_| invalid("Invalid digest"))?)
        };
        let result = transaction(source, target, base, expected, raw_patch != 0)?;
        let boxed = result.into_boxed_slice();
        *len = boxed.len();
        *out = Box::into_raw(boxed).cast();
        Ok(())
    })())
}
