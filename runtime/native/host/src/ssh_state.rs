// Fixed local SSH identity lifecycle, included in the pinned POSIX state owner.
fn ssh_error(message: &'static str) -> Error {
    Error::Project(message)
}
fn ssh_required(dir: &File, name: &CStr) -> Result<Vec<u8>> {
    mount_file(dir, name, true, MAX_STATE, false)
        .map_err(|e| {
            if matches!(e, Error::State(_)) {
                ssh_error("Unsafe VM SSH file")
            } else {
                e
            }
        })?
        .ok_or_else(|| ssh_error("Missing VM SSH file"))
}
fn ssh_text(raw: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(raw)
        .map_err(|_| ssh_error("Invalid VM SSH metadata"))?
        .replace("\r\n", "\n")
        .replace('\r', "\n"))
}
fn ssh_public(raw: Vec<u8>) -> Result<String> {
    lyra_runtime_core::vm_ssh::public_key(&ssh_text(raw)?, false)
        .ok_or_else(|| ssh_error("Invalid VM SSH public key"))
}
fn ssh_path(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| ssh_error("Unsafe SSH configuration path"))
}
fn ssh_quote(path: &Path) -> Result<String> {
    lyra_runtime_core::vm_ssh::quote(ssh_path(path)?)
        .ok_or_else(|| ssh_error("Unsafe SSH configuration path"))
}
fn ssh_conf(path: &Path, name: &str, port: u16) -> Result<String> {
    lyra_runtime_core::vm_ssh::client_config(
        name,
        port,
        ssh_path(&path.join("client"))?,
        ssh_path(&path.join("known_hosts"))?,
    )
    .ok_or_else(|| ssh_error("Unsafe SSH configuration path"))
}
use lyra_runtime_core::vm_ssh::known_hosts as ssh_known;
fn ssh_seed_value(dir: &File) -> Result<serde_json::Value> {
    Ok(serde_json::json!({
        "ssh_authorized_keys":[ssh_public(ssh_required(dir,c"client.pub")?)?],
        "ssh_deletekeys":true,"ssh_genkeytypes":[],
        "ssh_keys":{
          "ed25519_private":ssh_text(ssh_required(dir,c"guest-host")?)?,
          "ed25519_public":ssh_public(ssh_required(dir,c"guest-host.pub")?)?
        }
    }))
}
fn ssh_keygen(directory: &Path, key: &str) -> Result<()> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut child = Command::new("/usr/bin/ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "lyra-local",
            "-f",
            key,
        ])
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(ssh_error("OpenSSH key generation failed"))
                }
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ssh_error("OpenSSH key generation failed"));
            }
        }
    }
}
fn ssh_unlink(dir: &File, name: &CStr, allow_missing: bool) -> Result<()> {
    match stat_at(dir, name) {
        Ok(st) => {
            check_file(&st, true)?;
        }
        Err(e) if allow_missing && missing(&e) => return Ok(()),
        Err(e) => return Err(e),
    }
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    dir.sync_all()?;
    Ok(())
}
fn marker_name(name: &str) -> Result<CString> {
    match name {
        "ssh-bootstrap" | "mount-service" | "ssh-forwarding-version" => cstring(name.as_bytes()),
        _ => Err(Error::Invalid),
    }
}
impl StateRoot {
    fn ssh_directory(&self, name: &str) -> Result<Option<File>> {
        let vm = self.mount_vm(name)?;
        match mount_dir(&vm, c"ssh") {
            Ok(fd) => Ok(Some(fd)),
            Err(e) if missing(&e) => Ok(None),
            Err(_) => Err(ssh_error("Unsafe VM SSH directory")),
        }
    }
    pub fn ssh_load(&self, name: &str) -> Result<Option<u16>> {
        let Some(dir) = self.ssh_directory(name)? else {
            return Ok(None);
        };
        let val: serde_json::Value = serde_json::from_slice(&ssh_required(&dir, c"port.json")?)
            .map_err(|_| ssh_error("Invalid local SSH port"))?;
        let port = val
            .as_u64()
            .filter(|n| (1024..=65535).contains(n))
            .ok_or_else(|| ssh_error("Invalid local SSH port"))? as u16;
        let key = ssh_public(ssh_required(&dir, c"guest-host.pub")?)?;
        if ssh_text(ssh_required(&dir, c"known_hosts")?)? != ssh_known(port, &key) {
            return Err(ssh_error("VM SSH host key metadata changed"));
        }
        // Check the client private key's identity and permissions without reading bytes.
        let st = stat_at(&dir, c"client")?;
        let id = check_file(&st, true).map_err(|_| ssh_error("Unsafe VM SSH file"))?;
        check_open(
            &file(unsafe { libc::openat(dir.as_raw_fd(), c"client".as_ptr(), RD) })?,
            id,
            true,
        )
        .map_err(|_| ssh_error("Unsafe VM SSH file"))?;
        if ssh_text(ssh_required(&dir, c"client.conf")?)?
            != ssh_conf(&self.path.join("vms").join(name).join("ssh"), name, port)?
        {
            return Err(ssh_error("VM SSH alias configuration changed"));
        }
        Ok(Some(port))
    }
    pub fn ssh_public(&self, name: &str) -> Result<String> {
        ssh_public(ssh_required(
            &self
                .ssh_directory(name)?
                .ok_or_else(|| ssh_error("Missing VM SSH directory"))?,
            c"client.pub",
        )?)
    }
    pub(crate) fn clean_ssh_host_public(&self, name: &str) -> Result<String> {
        ssh_public(ssh_required(&self.ssh_directory(name)?.ok_or_else(|| ssh_error("Missing VM SSH directory"))?, c"guest-host.pub")?)
    }
    pub fn ssh_seed(&self, name: &str) -> Result<serde_json::Value> {
        ssh_seed_value(
            &self
                .ssh_directory(name)?
                .ok_or_else(|| ssh_error("Missing VM SSH directory"))?,
        )
    }
    pub fn ssh_prepare(
        &self,
        name: &str,
        reserved: &[u16],
        seed: bool,
    ) -> Result<(u16, Option<serde_json::Value>)> {
        if !Path::new("/usr/bin/ssh").is_file() || !Path::new("/usr/bin/ssh-keygen").is_file() {
            return Err(ssh_error("OpenSSH client tools are unavailable"));
        }
        let vm = self.mount_vm(name)?;
        let identity = checked_dir(&vm, true)?;
        absent(&vm, c"ssh")?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| bad())?;
        let staged_name = format!(".ssh-stage-{}", crate::hex(&nonce));
        let leaf = cstring(staged_name.as_bytes())?;
        if unsafe { libc::mkdirat(vm.as_raw_fd(), leaf.as_ptr(), 0o700) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let stage = mount_dir(&vm, &leaf)?;
        let path = self.path.join("vms").join(name).join(&staged_name);
        let mut published = false;
        let result = (|| {
            for key in ["client", "guest-host"] {
                ssh_keygen(&path, key)?;
                for n in [key.to_owned(), format!("{key}.pub")] {
                    let n = cstring(n.as_bytes())?;
                    let fd = file(unsafe { libc::openat(stage.as_raw_fd(), n.as_ptr(), RD) })?;
                    let md = fd.metadata()?;
                    if !md.is_file() || md.uid() != unsafe { libc::geteuid() } || md.nlink() != 1 {
                        return Err(bad());
                    }
                    fd.set_permissions(fs::Permissions::from_mode(0o600))?;
                    fd.sync_all()?;
                }
            }
            let mut selected = None;
            for _ in 0..32 {
                let socket = std::net::TcpListener::bind(("127.0.0.1", 0))?;
                let port = socket.local_addr()?.port();
                if port >= 1024 && !reserved.contains(&port) {
                    selected = Some(port);
                    break;
                }
            }
            let port = selected.ok_or_else(|| ssh_error("No unused local SSH port"))?;
            let key = ssh_public(ssh_required(&stage, c"guest-host.pub")?)?;
            write_new(&stage, c"port.json", port.to_string().as_bytes())?;
            write_new(&stage, c"known_hosts", ssh_known(port, &key).as_bytes())?;
            write_new(
                &stage,
                c"client.conf",
                ssh_conf(&self.path.join("vms").join(name).join("ssh"), name, port)?.as_bytes(),
            )?;
            let config = if seed {
                Some(ssh_seed_value(&stage)?)
            } else {
                ssh_unlink(&stage, c"guest-host", false)?;
                None
            };
            stage.sync_all()?;
            if checked_dir(&self.mount_vm(name)?, true)? != identity
                || checked_dir(&mount_dir(&vm, &leaf)?, true)? != checked_dir(&stage, true)?
            {
                return Err(bad());
            }
            absent(&vm, c"ssh")?;
            rename_mount(&vm, &leaf, &vm, c"ssh")?;
            published = true;
            vm.sync_all()?;
            Ok((port, config))
        })();
        if result.is_err() && !published {
            // The stage contains only fixed generated files. Never clean the
            // published identity directory after an uncertain rename.
            for n in [
                c"client",
                c"client.pub",
                c"guest-host",
                c"guest-host.pub",
                c"port.json",
                c"known_hosts",
                c"client.conf",
            ] {
                if mount_dir(&vm, &leaf).is_ok() {
                    unsafe {
                        libc::unlinkat(stage.as_raw_fd(), n.as_ptr(), 0);
                    }
                }
            }
            unsafe {
                libc::unlinkat(vm.as_raw_fd(), leaf.as_ptr(), libc::AT_REMOVEDIR);
            }
        }
        result
    }
    pub fn ssh_forget_guest(&self, name: &str) -> Result<()> {
        ssh_unlink(
            &self
                .ssh_directory(name)?
                .ok_or_else(|| ssh_error("Missing VM SSH directory"))?,
            c"guest-host",
            false,
        )
    }
    pub fn ssh_pin(&self, name: &str, port: u16, key: &str) -> Result<()> {
        self.ssh_pin_inner(name, port, key, || Ok(()))
    }
    fn ssh_pin_inner(
        &self,
        name: &str,
        port: u16,
        key: &str,
        fault: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.ssh_load(name)? != Some(port) || ssh_public(key.as_bytes().to_vec())? != key {
            return Err(Error::Invalid);
        }
        let dir = self
            .ssh_directory(name)?
            .ok_or_else(|| ssh_error("Missing VM SSH directory"))?;
        let old = ssh_required(&dir, c"guest-host.pub")?;
        let old_known = ssh_required(&dir, c"known_hosts")?;
        let public_path = format!("vms/{name}/ssh/guest-host.pub");
        let known_path = format!("vms/{name}/ssh/known_hosts");
        self.write(&public_path, format!("{key}\n").as_bytes())?;
        let result = fault().and_then(|_| self.write(&known_path, ssh_known(port, key).as_bytes()));
        if let Err(e) = result {
            self.write(&known_path, &old_known)?;
            self.write(&public_path, &old)?;
            return Err(e);
        }
        dir.sync_all()?;
        Ok(())
    }
    pub fn marker_read(&self, name: &str, marker: &str) -> Result<Option<Vec<u8>>> {
        mount_file(
            &self.mount_vm(name)?,
            &marker_name(marker)?,
            true,
            MAX_STATE,
            false,
        )
    }
    pub fn marker_write(&self, name: &str, marker: &str, body: &[u8]) -> Result<()> {
        self.marker_read(name, marker)?;
        self.write(&format!("vms/{name}/{marker}"), body)
    }
    pub fn marker_remove(&self, name: &str, marker: &str) -> Result<()> {
        ssh_unlink(&self.mount_vm(name)?, &marker_name(marker)?, true)
    }
}

#[cfg(test)]
mod ssh_state_tests {
    use super::*;
    fn dir(path: &Path) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[test]
    fn ssh_seed_lifecycle_and_pin_failure() {
        let home = std::env::temp_dir().join(format!("lyra-ssh-state-test-{}", std::process::id()));
        dir(&home);
        let home = home.canonicalize().unwrap();
        let state = home.join("state");
        dir(&state);
        dir(&state.join("vms"));
        let name = "lyra-qemu-test";
        let vm = state.join("vms").join(name);
        dir(&vm);
        let source = home.join("source");
        dir(&source);
        let root = StateRoot::open(&state, &source, &home).unwrap();
        assert_eq!(root.ssh_load(name).unwrap(), None);
        if Path::new("/usr/bin/ssh-keygen").is_file() && Path::new("/usr/bin/ssh").is_file() {
            let (port, seed) = root.ssh_prepare(name, &[], true).unwrap();
            let seed = seed.unwrap();
            assert_eq!(root.ssh_load(name).unwrap(), Some(port));
            assert_eq!(
                seed["ssh_authorized_keys"][0],
                root.ssh_public(name).unwrap()
            );
            assert!(seed["ssh_keys"]["ed25519_private"]
                .as_str()
                .unwrap()
                .starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
            assert!(!serde_json::to_string(&seed)
                .unwrap()
                .contains(&fs::read_to_string(vm.join("ssh/client")).unwrap()));
            root.ssh_forget_guest(name).unwrap();
            assert!(!vm.join("ssh/guest-host").exists());
            assert!(root.ssh_seed(name).is_err());
            let before = fs::read(vm.join("ssh/guest-host.pub")).unwrap();
            let known = fs::read(vm.join("ssh/known_hosts")).unwrap();
            let new = "ssh-ed25519 YWJj";
            assert!(root
                .ssh_pin_inner(name, port, new, || Err(Error::Invalid))
                .is_err());
            assert_eq!(fs::read(vm.join("ssh/guest-host.pub")).unwrap(), before);
            assert_eq!(fs::read(vm.join("ssh/known_hosts")).unwrap(), known);
            root.ssh_pin(name, port, new).unwrap();
            assert_eq!(root.ssh_load(name).unwrap(), Some(port));
            // An interrupted paired publication remains fail closed on reopen.
            root.write(
                &format!("vms/{name}/ssh/guest-host.pub"),
                b"ssh-ed25519 ZGVm\n",
            )
            .unwrap();
            assert!(root.ssh_load(name).is_err());
            let late = "lyra-qemu-late";
            dir(&state.join("vms").join(late));
            let (late_port, seed) = root.ssh_prepare(late, &[port], false).unwrap();
            assert!(seed.is_none() && late_port != port);
            assert!(!state.join("vms").join(late).join("ssh/guest-host").exists());
        }
        root.marker_write(name, "ssh-bootstrap", b"pending")
            .unwrap();
        assert_eq!(
            root.marker_read(name, "ssh-bootstrap").unwrap().as_deref(),
            Some(b"pending".as_slice())
        );
        assert!(root.marker_write(name, "../outside", b"bad").is_err());
        assert!(root
            .marker_write(name, "ssh-bootstrap", &vec![0; MAX_STATE + 1])
            .is_err());
        assert_eq!(
            root.marker_read(name, "ssh-bootstrap").unwrap().as_deref(),
            Some(b"pending".as_slice())
        );
        fs::set_permissions(vm.join("ssh-bootstrap"), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(root
            .write(&format!("vms/{name}/ssh-bootstrap"), b"new")
            .is_err());
        fs::set_permissions(vm.join("ssh-bootstrap"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&vm, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(root
            .write(&format!("vms/{name}/ssh-bootstrap"), b"new")
            .is_err());
        fs::set_permissions(&vm, fs::Permissions::from_mode(0o700)).unwrap();
        root.marker_remove(name, "ssh-bootstrap").unwrap();
        assert!(root.marker_read(name, "ssh-bootstrap").unwrap().is_none());
        drop(root);
        fs::remove_dir_all(home).unwrap();
    }
}
