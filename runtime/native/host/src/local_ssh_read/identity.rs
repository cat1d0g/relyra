// Fixed private StateRoot SSH identity; no key contents or credentials
// copied. OpenSSH alone consumes its own per-VM client key.
use super::*;
use std::ffi::CStr;
use std::os::unix::fs::MetadataExt;

const LEAVES: [&CStr; 6] = [
    c"client",
    c"client.pub",
    c"guest-host.pub",
    c"known_hosts",
    c"client.conf",
    c"port.json",
];
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp(u64, u64, u64, i64, i64, i64, i64);
fn stamp(file: &File, directory: bool) -> Result<Stamp> {
    let m = file.metadata()?;
    if m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || if directory {
            !m.is_dir()
        } else {
            !m.is_file() || m.nlink() != 1
        }
    {
        return Err(Error::UnsafeDirectory);
    }
    Ok(Stamp(
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}
fn openat(dir: &File, leaf: &CStr, directory: bool) -> Result<File> {
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | libc::O_CLOEXEC
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(dir.as_raw_fd(), leaf.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    stamp(&file, directory)?;
    Ok(file)
}
fn dir_id(file: &File) -> Result<(u64, u64)> {
    let stamp = stamp(file, true)?;
    Ok((stamp.0, stamp.1))
}

pub(in crate::qmp_registry) struct Identity {
    state: Arc<StateRoot>,
    name: String,
    vm: (u64, u64),
    pub(in crate::qmp_registry) port: u16,
    dir: File,
    files: Vec<(File, Stamp)>,
    signature: [u8; 32],
    public: String,
}
impl Identity {
    pub(in crate::qmp_registry) fn capture(
        state: Arc<StateRoot>,
        name: &str,
        vm: (u64, u64),
        port: u16,
    ) -> Result<Self> {
        state.verify()?;
        if state.ssh_load(name)? != Some(port) {
            return Err(stale());
        }
        let vmfd = state.owner_vm_dir(name)?;
        if dir_id(&vmfd)? != vm {
            return Err(stale());
        }
        let dir = openat(&vmfd, c"ssh", true)?;
        let mut files = Vec::new();
        for leaf in LEAVES {
            let f = openat(&dir, leaf, false)?;
            let id = stamp(&f, false)?;
            files.push((f, id));
        }
        let signature = state.owner_vm_ssh_signature(name)?.ok_or_else(stale)?;
        let public = state.ssh_public(name)?;
        let out = Self {
            state,
            name: name.into(),
            vm,
            port,
            dir,
            files,
            signature,
            public,
        };
        out.check()?;
        Ok(out)
    }
    // Duplicate the exact admitted SSH identity for the owner-controlled
    // Paseo service worker; never silently accept a replacement key set.
    pub(super) fn duplicate(&self) -> Result<Self> {
        self.check()?;
        let next = Self::capture(self.state.clone(), &self.name, self.vm, self.port)?;
        if next.signature != self.signature
            || dir_id(&next.dir)? != dir_id(&self.dir)?
            || !next.files.iter().zip(&self.files).all(|(a, b)| a.1 == b.1)
        {
            return Err(stale());
        }
        Ok(next)
    }
    pub(in crate::qmp_registry) fn check(&self) -> Result<()> {
        self.state.verify()?;
        let vm = self.state.owner_vm_dir(&self.name)?;
        if dir_id(&vm)? != self.vm
            || dir_id(&openat(&vm, c"ssh", true)?)? != dir_id(&self.dir)?
            || self.state.ssh_load(&self.name)? != Some(self.port)
            || self.state.owner_vm_ssh_signature(&self.name)? != Some(self.signature)
            || self.state.ssh_public(&self.name)? != self.public
        {
            return Err(stale());
        }
        for (leaf, (file, expected)) in LEAVES.into_iter().zip(&self.files) {
            if stamp(file, false)? != *expected
                || stamp(&openat(&self.dir, leaf, false)?, false)? != *expected
            {
                return Err(stale());
            }
        }
        Ok(())
    }
    // The local authenticated owner may use the exact already-published
    // OpenSSH profile. check() reopens the pinned leaves and ssh_load()
    // compares client.conf with the native canonical loopback configuration.
    // No contents, private key path, or arbitrary requested path returned.
    pub(in crate::qmp_registry) fn owner_profile(&self) -> Result<(String, String)> {
        self.check()?;
        if !crate::vm_registry::valid_vm_name(&self.name) {
            return Err(stale());
        }
        let path = self
            .state
            .path()
            .join("vms")
            .join(&self.name)
            .join("ssh")
            .join("client.conf");
        if !path.is_absolute() || path.canonicalize()?.as_os_str() != path.as_os_str() {
            return Err(stale());
        }
        let path = path.to_str().ok_or_else(stale)?.to_owned();
        self.check()?;
        Ok((path, self.name.clone()))
    }
    #[allow(dead_code)] // used by the existing staged bootstrap fixture
    pub(in crate::qmp_registry) fn public(&self) -> &str {
        &self.public
    }
    #[allow(dead_code)] // used by the existing staged bootstrap fixture
    pub(in crate::qmp_registry) fn same_state(&self, state: &Arc<StateRoot>) -> bool {
        Arc::ptr_eq(&self.state, state)
    }
    /// After *only* the typed bootstrap pin publication: admit the new
    /// host public/known hosts pair, preserving all other exact files and
    /// client identity. No stale automatic recapture on ordinary verify.
    #[allow(dead_code)] // used by the existing staged bootstrap fixture
    pub(in crate::qmp_registry) fn after_pin(&self) -> Result<Self> {
        let next = Self::capture(self.state.clone(), &self.name, self.vm, self.port)?;
        if dir_id(&next.dir)? != dir_id(&self.dir)?
            || next.public != self.public
            || [0usize, 1, 4, 5]
                .iter()
                .any(|i| self.files[*i].1 != next.files[*i].1)
        {
            return Err(stale());
        }
        Ok(next)
    }
    #[allow(dead_code)] // used by the existing staged bootstrap fixture
    pub(in crate::qmp_registry) fn command(&self) -> Result<Command> {
        self.fixed_command("uname -s")
    }
    pub(in crate::qmp_registry) fn fixed_command(&self, remote: &str) -> Result<Command> {
        let mut command = self.command_base()?;
        command.args(["ubuntu@127.0.0.1", remote]);
        Ok(command)
    }
    pub(super) fn interactive_command(&self) -> Result<Command> {
        let mut command = self.command_base()?;
        // A forced remote PTY; no local SSH escape commands, no forwarding,
        // no forwarding agent/configuration supplied by the browser.
        command.env("TERM", "xterm-256color").args([
            "-tt",
            "-e",
            "none",
            "-o",
            "EscapeChar=none",
            "ubuntu@127.0.0.1",
        ]);
        Ok(command)
    }
    fn command_base(&self) -> Result<Command> {
        use std::os::unix::process::CommandExt;
        self.check()?;
        let mut command = Command::new("/usr/bin/ssh");
        command.env_clear().env("LC_ALL", "C").args([
            "-F",
            "/dev/null",
            "-p",
            &self.port.to_string(),
            "-i",
            "./client",
            "-o",
            "UserKnownHostsFile=./known_hosts",
            "-o",
            "GlobalKnownHostsFile=/dev/null",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "HostKeyAlgorithms=ssh-ed25519",
            "-o",
            "IdentitiesOnly=yes",
            "-o",
            "IdentityAgent=none",
            "-o",
            "ForwardAgent=no",
            "-o",
            "ForwardX11=no",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            // Explicit existing no-user-config defaults, no helper process,
            // host key update, control socket or background session.
            "-o",
            "ProxyCommand=none",
            "-o",
            "ProxyJump=none",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "PermitLocalCommand=no",
            "-o",
            "UpdateHostKeys=no",
            "-o",
            "ControlMaster=no",
            "-o",
            "ControlPersist=no",
        ]);
        let fd = self.dir.as_raw_fd();
        // Descriptor remains owned for duration of synchronous child.
        unsafe {
            command.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(command)
    }
    pub(super) fn state_path(&self) -> Result<&std::path::Path> {
        self.check()?;
        Ok(self.state.path())
    }
    #[allow(dead_code)] // used by the existing staged bootstrap fixture
    pub(in crate::qmp_registry) fn signature(&self) -> [u8; 32] {
        self.signature
    }
}
