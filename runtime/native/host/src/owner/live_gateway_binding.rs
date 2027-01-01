// Direct gateway binding, included inside transparent_gateway.rs. The staged
// resource fixture selects only its fixed disabled credential-free synthetic
// network. Credentials never enter argv/JSON replies/logs.
use crate::owner::vm_store::Network;

impl DirectProxyConfig {
    /// Existing persisted typed owner profile, never a guest/request path.
    /// Exact old SocksProxy.parse UTF-8 length-prefixed authentication; proxy
    /// credentials stay private in memory in the existing Gate/Proxy type.
    pub(crate) fn from_owner_network(network: &Network) -> Result<Self> {
        let stored = crate::strict_json::parse(&network.persisted()).map_err(|_| invalid())?;
        let value = stored
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("socks5"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(invalid)?;
        let proxy = lyra_runtime_core::vm_network::Socks::parse(value).map_err(|_| invalid())?;
        Self::checked(proxy.host.to_owned(), proxy.port, proxy.auth())
    }
}

/// The private *fixed owner cache descriptor* and reviewed source directory
/// come from the already guarded owner. Native CachedBinary remains sole
/// executable identity/mode pin. Same old cached_ready freshness check, with
/// exact fixed source names and recheck before handoff; no build/download.
pub(crate) struct ReviewedGatewayBinary {
    binary: CachedBinary,
    source: PathBuf,
}
impl ReviewedGatewayBinary {
    pub(crate) fn from_owner_cache(bin: File, source: &std::path::Path) -> Result<Self> {
        let result = Self {
            binary: CachedBinary::open(bin)?,
            source: source.to_owned(),
        };
        result.check()?;
        Ok(result)
    }
    fn check(&self) -> Result<()> {
        self.binary.check()?;
        let binary_time = self.binary.file.metadata()?.modified()?;
        if self.source.canonicalize()? != self.source
            || !fs::symlink_metadata(&self.source)?.is_dir()
        {
            return Err(invalid());
        }
        for name in ["main.go", "go.mod", "go.sum"] {
            let path = self.source.join(name);
            let m = fs::symlink_metadata(&path)?;
            if !m.is_file() || path.canonicalize()? != path || m.modified()? > binary_time {
                return Err(Error::Project("Reviewed cached gateway is absent or stale"));
            }
        }
        self.binary.check()
    }
}
impl DirectGatewayResource {
    /// Future single owner startup uses exactly this pinned reviewed cache and
    /// typed admitted stored Network. The caller has verified the VM's current
    /// metadata, acquired the same private transport directory and SSH port,
    /// and will keep this resource until QEMU reap. No new helper/state pipe.
    pub(crate) fn start_reviewed(
        transport: File,
        reviewed: ReviewedGatewayBinary,
        ssh: u16,
        network: &Network,
        enabled: bool,
    ) -> Result<Self> {
        reviewed.check()?;
        let proxy = DirectProxyConfig::from_owner_network(network)?;
        Self::start_pinned(transport, reviewed.binary, ssh, proxy, enabled)
    }
}

#[cfg(test)]
mod direct_gateway_binding_tests {
    use super::*;
    #[test]
    fn owner_network_exact_old_socks_bytes() {
        let rows: serde_json::Value = if let Some(oracle) =
            std::env::var_os("LYRA_GATEWAY_BINDING_ORACLE")
        {
            serde_json::from_slice(&fs::read(oracle).unwrap()).unwrap()
        } else {
            serde_json::json!([
                {"input":"127.0.0.1:1","expected":{"host":"127.0.0.1","port":1,"auth":[]}},
                {"input":"fixture.invalid:1080:u:p","expected":{"host":"fixture.invalid","port":1080,"auth":[1,1,117,1,112]}},
                {"input":"fixture.invalid:0","expected":null}
            ])
        };
        for row in rows.as_array().unwrap() {
            let requested = Network::requested(serde_json::json!({"socks5":row["input"]}));
            let result = requested.and_then(|n| DirectProxyConfig::from_owner_network(&n));
            if row["expected"].is_null() {
                assert!(result.is_err(), "invalid synthetic input accepted");
                continue;
            }
            let p = result.expect("valid synthetic profile denied").0;
            assert_eq!(
                serde_json::json!({"host":p.host,"port":p.port,"auth":p.auth}),
                row["expected"]
            );
        }
        for raw in ["offline", "proxy-lab", "proxy-dev"] {
            let p = Network::parse(serde_json::json!(raw), true).unwrap();
            assert!(DirectProxyConfig::from_owner_network(&p).is_err());
        }
    }
    #[test]
    fn checked_cache_freshness_identity_without_executing() {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("lyra-gateway-binding-test-{}", crate::hex(&nonce)));
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let cleanup = Clean(root.clone());
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let src = root.join("gateway");
        let bin = root.join("bin");
        for p in [&src, &bin] {
            fs::create_dir(p).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let older = std::time::UNIX_EPOCH + Duration::from_secs(1000);
        let newer = older + Duration::from_secs(1000);
        for n in ["main.go", "go.mod", "go.sum"] {
            let p = src.join(n);
            fs::write(&p, b"pure synthetic source").unwrap();
            File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(older)
                .unwrap();
        }
        let exe = bin.join("lyra-gateway");
        fs::write(&exe, b"synthetic metadata, never executed").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        File::options()
            .write(true)
            .open(&exe)
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let reviewed =
            ReviewedGatewayBinary::from_owner_cache(File::open(&bin).unwrap(), &src).unwrap();
        File::options()
            .write(true)
            .open(src.join("main.go"))
            .unwrap()
            .set_modified(newer + Duration::from_secs(1))
            .unwrap();
        assert!(reviewed.check().is_err());
        assert!(ReviewedGatewayBinary::from_owner_cache(File::open(&bin).unwrap(), &src).is_err());
        File::options()
            .write(true)
            .open(src.join("main.go"))
            .unwrap()
            .set_modified(older)
            .unwrap();
        assert!(reviewed.check().is_ok());
        fs::rename(&exe, bin.join("old")).unwrap();
        fs::write(&exe, b"different synthetic file").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(reviewed.check().is_err());
        drop(cleanup);
    }
}
