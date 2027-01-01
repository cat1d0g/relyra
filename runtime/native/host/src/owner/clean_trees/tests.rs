use super::*;
use crate::{owner::vm_store::VmStore, projects::Index};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf, process::Command, sync::Arc};
const VM: &str = "lyra-qemu-offline";
const TOKEN: &str = "1234567890abcdef1234567890abcdef";

#[test]
fn exact_owner_operations_no_paths_commands_or_mount_claims() {
    let request =
        json!({"name":VM,"operation":"worktree-create","project":"0123456789abcdef","token":TOKEN});
    assert_eq!(
        parse(&request).unwrap(),
        (
            VM,
            Action::Create {
                key: "0123456789abcdef",
                token: Some(TOKEN)
            }
        )
    );
    for field in [
        "path", "cwd", "command", "branch", "mounted", "filters", "mode",
    ] {
        let mut bad = request.clone();
        bad[field] = json!("ignored");
        assert!(parse(&bad).is_err());
    }
    for bad in [
        json!(".."),
        json!("A".repeat(32)),
        json!("0".repeat(33)),
        Value::Null,
    ] {
        let mut copy = request.clone();
        copy["token"] = bad;
        assert!(parse(&copy).is_err());
    }
    assert!(parse(&json!({"name":VM,"operation":"worktree-list","token":TOKEN})).is_err());
    assert!(parse(&json!({"name":VM,"operation":"worktree-detach"})).is_err());
    assert!(parse(&json!({"name":"../../","operation":"worktree-list"})).is_err());
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn private(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}

#[test]
fn fixed_git_preserves_dirty_files_and_grants_are_pinned_to_one_vm() {
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).unwrap();
    let tmp = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("lyra-trees-{}", crate::hex(&nonce)));
    private(&tmp);
    let temp = Temp(tmp);
    let state = temp.0.join("state");
    let repo = temp.0.join("source");
    let runtime = temp.0.join("runtime");
    let home = temp.0.join("home");
    for path in [&state, &repo, &runtime, &home] {
        private(path);
    }
    let git = |args: &[&str]| {
        assert!(Command::new("/usr/bin/git")
            .current_dir(&repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false"
            ])
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    git(&["init", "--quiet", "--template="]);
    fs::write(repo.join("hello"), b"committed").unwrap();
    git(&["add", "--", "hello"]);
    git(&[
        "-c",
        "user.name=Local",
        "-c",
        "user.email=local@example.invalid",
        "commit",
        "-qm",
        "local",
    ]);
    fs::write(repo.join("hello"), b"dirty source").unwrap();

    let root = Arc::new(StateRoot::open(&state, &runtime, &home).unwrap());
    let store = VmStore::new(root.clone(), home.clone(), vec![runtime], false, false).unwrap();
    let mut index = Index::load(&root, &home).unwrap();
    let key = index
        .add(&root, &home, &state, repo.to_str().unwrap())
        .unwrap();
    let rw = store
        .approve_shares(&json!([{"key":key,"mode":"read-write"}]))
        .unwrap();
    let ro = store.approve_shares(&json!([key])).unwrap();
    assert!(source(&index, &rw, &key, true).is_err());
    index.shared(&root, &key, true).unwrap();
    assert!(source(&index, &ro, &key, true).is_err());
    let base = source(&index, &rw, &key, true).unwrap();
    let grant = MountReceipt::capture(&store, VM, &rw, &home).unwrap();
    let parent = root.pin_worktree_parent(true).unwrap();
    let path = state
        .join("worktrees")
        .join(format!("lyra-wt-{TOKEN}-source"));
    // A linked base cannot create arbitrary metadata outside the authorized
    // project. A nested symlink or config include is also refused, without
    // creating a checkout. The real local repository remains usable after
    // the owner removes the unsafe condition.
    let linked = temp.0.join("linked");
    private(&linked);
    fs::write(
        linked.join(".git"),
        format!("gitdir: {}\n", repo.join(".git").display()),
    )
    .unwrap();
    let md = fs::symlink_metadata(&linked).unwrap();
    assert!(!lyra_runtime_core::owner_worktree_base_supported(&linked));
    assert!(
        lyra_runtime_core::create_owner_worktree(&linked, [md.dev(), md.ino()], &path, TOKEN)
            .is_err()
    );
    assert!(!path.exists());
    let redirect = repo.join(".git/objects/info/alternates");
    fs::write(&redirect, repo.display().to_string()).unwrap();
    assert!(!lyra_runtime_core::owner_worktree_base_supported(&repo));
    assert!(lyra_runtime_core::create_owner_worktree(&repo, base.identity, &path, TOKEN).is_err());
    fs::remove_file(redirect).unwrap();
    let link = repo.join(".git/objects/unsafe");
    std::os::unix::fs::symlink(&home, &link).unwrap();
    assert!(lyra_runtime_core::create_owner_worktree(&repo, base.identity, &path, TOKEN).is_err());
    fs::remove_file(link).unwrap();
    let config = repo.join(".git/config");
    let original_config = fs::read(&config).unwrap();
    git(&[
        "config",
        "--local",
        "include.path",
        home.join("missing").to_str().unwrap(),
    ]);
    assert!(lyra_runtime_core::create_owner_worktree(&repo, base.identity, &path, TOKEN).is_err());
    fs::write(config, original_config).unwrap();
    assert!(!path.exists());
    assert!(lyra_runtime_core::owner_worktree_base_supported(&repo));
    let commit =
        lyra_runtime_core::create_owner_worktree(&repo, base.identity, &path, TOKEN).unwrap();
    check_parent(&root, &parent).unwrap();
    let tree = Checkout::open(&root, &home, &path).unwrap();
    grant.revalidate(&store).unwrap();
    assert_eq!(fs::read(path.join("hello")).unwrap(), b"committed");
    assert_eq!(fs::read(repo.join("hello")).unwrap(), b"dirty source");
    fs::write(path.join("hello"), b"dirty worktree").unwrap();
    let row = json!({"name":tree.project.name,"identity":tree.project.identity,"project":key,
        "source":key,"commit":commit,"vms":[VM]});
    worktrees::update(&root, TOKEN, VM, &serde_json::to_vec(&row).unwrap(), true).unwrap();
    assert!(grant.revalidate(&store).is_err());
    let approved = MountReceipt::capture(&store, VM, &rw, &home).unwrap();
    assert_eq!(
        tree.view(&approved, TOKEN, &row).unwrap()["mode"],
        "read-write"
    );
    let readonly = MountReceipt::capture(&store, VM, &ro, &home).unwrap();
    assert_eq!(
        tree.view(&readonly, TOKEN, &row).unwrap()["mode"],
        "read-only"
    );
    let other = MountReceipt::capture(&store, "lyra-qemu-other", &rw, &home).unwrap();
    assert!(tree.view(&other, TOKEN, &row).is_err());
    assert!(check_vm_release(&root, VM).is_err());
    assert!(check_project_release(&root, &key).is_err());
    let before = root.read(INDEX).unwrap();
    let rows = worktrees::load(&root).unwrap();
    assert!(withdrawal(rows.clone(), TOKEN, "lyra-qemu-other").is_err());
    fs::rename(&path, state.join("saved")).unwrap();
    private(&path);
    assert!(tree.view(&approved, TOKEN, &row).is_err());
    assert!(approved.revalidate(&store).is_err());
    let next = withdrawal(rows, TOKEN, VM).unwrap();
    assert!(root.publish_worktrees(None, &next).is_err());
    root.publish_worktrees(before.as_deref(), &next).unwrap();
    check_vm_release(&root, VM).unwrap();
    check_project_release(&root, &key).unwrap();
    assert_eq!(
        fs::read(state.join("saved/hello")).unwrap(),
        b"dirty worktree"
    );
    assert_eq!(fs::read(repo.join("hello")).unwrap(), b"dirty source");
}
