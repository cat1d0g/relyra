// Included in the existing POSIX StateRoot module, not a second store. These
// operations reuse its descriptor checks and its exclusive writer lock. The
// module remains isolated until the direct owner pool is integrated.
impl StateRoot {
    pub(crate) fn owner_vm_identity(&self, name: &str) -> Result<(u64, u64)> {
        checked_dir(&self.mount_vm(name)?, true)
    }
    pub(crate) fn owner_vm_dir(&self, name: &str) -> Result<File> {
        self.mount_vm(name)
    }
    pub(crate) fn owner_vm_check_files(&self, name: &str) -> Result<()> {
        self.owner_vm_file_ids(name).map(|_| ())
    }
    pub(crate) fn owner_vm_file_ids(&self, name: &str) -> Result<[(u64, u64); 3]> {
        let vm = self.mount_vm(name)?;
        let mut ids = [(0, 0); 3];
        for (index, leaf) in [c"base.qcow2", c"overlay.qcow2", c"seed.iso"].into_iter().enumerate() {
            let id = check_file(&stat_at(&vm, leaf)?, true)?;
            let fd = file(unsafe { libc::openat(vm.as_raw_fd(), leaf.as_ptr(), RD) })?;
            check_open(&fd, id, true)?;
            ids[index] = id;
        }
        Ok(ids)
    }
    pub(crate) fn owner_vm_ssh_signature(&self, name: &str) -> Result<Option<[u8; 32]>> {
        use sha2::{Digest, Sha256};
        let Some(dir) = self.ssh_directory(name)? else {
            return Ok(None);
        };
        let mut h = Sha256::new();
        for leaf in [
            c"client.pub",
            c"guest-host.pub",
            c"known_hosts",
            c"client.conf",
            c"port.json",
        ] {
            let data = ssh_required(&dir, leaf)?;
            h.update((data.len() as u64).to_le_bytes());
            h.update(data);
        }
        // Never read or copy private key contents.
        let (dev, ino) = check_file(&stat_at(&dir, c"client")?, true)?;
        h.update(dev.to_le_bytes());
        h.update(ino.to_le_bytes());
        Ok(Some(h.finalize().into()))
    }
    pub(crate) fn owner_vm_ssh_info(&self, name: &str, port: u16) -> Result<(String, String)> {
        if self.ssh_load(name)? != Some(port) {
            return Err(bad());
        }
        let config = ssh_conf(&self.path.join("vms").join(name).join("ssh"), name, port)?;
        let include = format!(
            "Include {}",
            ssh_quote(&self.path.join("vms/lyra-qemu-*/ssh/client.conf"))?
        );
        Ok((config, include))
    }
    pub(crate) fn owner_vm_create_dir(&self, name: &str) -> Result<File> {
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let parent = self.walk_checked(&Self::parts("vms")?, true)?;
        let leaf = cstring(name.as_bytes())?;
        if unsafe { libc::mkdirat(parent.as_raw_fd(), leaf.as_ptr(), 0o700) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let vm = mount_dir(&parent, &leaf)?;
        let id = checked_dir(&vm, true)?;
        if checked_dir(&self.mount_vm(name)?, true)? != id {
            return Err(bad());
        }
        Ok(vm)
    }
    pub(crate) fn owner_vm_gateway_cache(&self) -> Result<File> {
        self.walk_checked(&Self::parts("cache/bin")?, true)
    }
    pub(crate) fn owner_setup_cache(&self) -> Result<File> {
        self.walk_checked(&Self::parts("cache")?, true)
    }
    pub(crate) fn owner_vm_cache(&self) -> Result<File> {
        self.walk_checked(&Self::parts("cache/images")?, true)
    }
    pub(crate) fn owner_vm_compare_write(
        &self,
        name: &str,
        leaf: &str,
        expected: Option<&[u8]>,
        raw: &[u8],
        identity: (u64, u64),
    ) -> Result<()> {
        if !valid_vm_name(name)
            || !matches!(leaf, "hardware.json" | "network.json" | "host-bridge.json")
        {
            return Err(Error::Invalid);
        }
        self.publish(
            &format!("vms/{name}/{leaf}"),
            raw,
            Some(expected),
            Some(identity),
        )
    }
    pub(crate) fn owner_vm_disk_stage(
        &self,
        name: &str,
        identity: (u64, u64),
    ) -> Result<(String, File, PathBuf)> {
        let vm = self.mount_vm(name)?;
        if checked_dir(&vm, true)? != identity {
            return Err(bad());
        }
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| bad())?;
        let stage = format!("disk-shrink-{}", crate::hex(&nonce));
        let leaf = cstring(stage.as_bytes())?;
        if unsafe { libc::mkdirat(vm.as_raw_fd(), leaf.as_ptr(), 0o700) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let fd = mount_dir(&vm, &leaf)?;
        let live = self.mount_vm(name)?;
        if checked_dir(&live, true)? != identity
            || checked_dir(&mount_dir(&live, &leaf)?, true)? != checked_dir(&fd, true)?
        {
            return Err(bad());
        }
        Ok((
            stage.clone(),
            fd,
            self.path.join("vms").join(name).join(stage),
        ))
    }
    pub(crate) fn owner_vm_disk_clean_stage(
        &self,
        name: &str,
        stage: &str,
        vm_identity: (u64, u64),
        stage_fd: &File,
    ) -> Result<()> {
        if !stage.starts_with("disk-shrink-")
            || stage.len() != 44
            || !stage[12..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Invalid);
        }
        let vm = self.mount_vm(name)?;
        let leaf = cstring(stage.as_bytes())?;
        if checked_dir(&vm, true)? != vm_identity
            || checked_dir(&mount_dir(&vm, &leaf)?, true)? != checked_dir(stage_fd, true)?
        {
            return Err(bad());
        }
        fs::remove_dir_all(self.path.join("vms").join(name).join(stage))?;
        Ok(())
    }
    pub(crate) fn owner_vm_mount_stage(
        &self,
        name: &str,
        identity: (u64, u64),
    ) -> Result<(String, File, PathBuf)> {
        let vm = self.mount_vm(name)?;
        if checked_dir(&vm, true)? != identity {
            return Err(bad());
        }
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| bad())?;
        let stage = format!("mount-update-{}", crate::hex(&nonce));
        let leaf = cstring(stage.as_bytes())?;
        if unsafe { libc::mkdirat(vm.as_raw_fd(), leaf.as_ptr(), 0o700) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let fd = mount_dir(&vm, &leaf)?;
        let live = self.mount_vm(name)?;
        if checked_dir(&live, true)? != identity
            || checked_dir(&mount_dir(&live, &leaf)?, true)? != checked_dir(&fd, true)?
        {
            return Err(bad());
        }
        Ok((
            stage.clone(),
            fd,
            self.path.join("vms").join(name).join(stage),
        ))
    }
    pub(crate) fn owner_vm_stage_shares(&self, stage: &File, data: &[u8]) -> Result<()> {
        if data.len() > MAX_STATE {
            return Err(Error::Invalid);
        }
        checked_dir(stage, true)?;
        write_new(stage, c"shares.json", data)
    }
    pub(crate) fn owner_vm_clean_stage(
        &self,
        name: &str,
        stage: &str,
        vm_identity: (u64, u64),
        stage_fd: &File,
    ) -> Result<()> {
        if !stage.starts_with("mount-update-")
            || stage.len() != 45
            || !stage[13..]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Invalid);
        }
        let vm = self.mount_vm(name)?;
        let leaf = cstring(stage.as_bytes())?;
        if checked_dir(&vm, true)? != vm_identity
            || checked_dir(&mount_dir(&vm, &leaf)?, true)? != checked_dir(stage_fd, true)?
        {
            return Err(bad());
        }
        fs::remove_dir_all(self.path.join("vms").join(name).join(stage))?;
        Ok(())
    }
    /// A named, stopped VM removal first moves the exact verified directory
    /// under a private tombstone. No stale identity can authorize deleting a
    /// newly created VM. If cleanup is uncertain leave the tombstone for a
    /// recovery decision; never retry the original operation blindly.
    pub(crate) fn owner_vm_remove(&self, name: &str, identity: (u64, u64)) -> Result<()> {
        if !valid_vm_name(name) {
            return Err(Error::Invalid);
        }
        let parent = self.walk_checked(&Self::parts("vms")?, true)?;
        let parent_id = checked_dir(&parent, true)?;
        let leaf = cstring(name.as_bytes())?;
        let vm = mount_dir(&parent, &leaf)?;
        if checked_dir(&vm, true)? != identity {
            return Err(bad());
        }
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| bad())?;
        let tomb = format!(".removed-vm-{}", crate::hex(&nonce));
        let dst = cstring(tomb.as_bytes())?;
        absent(&parent, &dst)?;
        let live = self.walk_checked(&Self::parts("vms")?, true)?;
        if checked_dir(&live, true)? != parent_id
            || checked_dir(&mount_dir(&live, &leaf)?, true)? != identity
        {
            return Err(bad());
        }
        rename_mount(&parent, &leaf, &parent, &dst)?;
        parent.sync_all()?;
        let moved = mount_dir(&parent, &dst)?;
        if checked_dir(&moved, true)? != identity
            || checked_dir(&self.walk_checked(&Self::parts("vms")?, true)?, true)? != parent_id
        {
            return Err(bad());
        }
        fs::remove_dir_all(self.path.join("vms").join(tomb))?;
        parent.sync_all()?;
        Ok(())
    }
}
