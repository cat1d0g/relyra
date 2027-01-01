// Included in transparent_gateway.rs. This is a
// direct same-process resource adapter around the existing Gate, Broker,
// CachedBinary and unchanged Go Ethernet child. No second gateway, new
// protocol, network policy or arbitrary executable/path. HTTP/guest requests
// do not construct this type; the VM owner supplies already validated config
// and rooted directory capabilities.
pub(crate) struct DirectProxyConfig(Arc<Proxy>);
impl DirectProxyConfig {
    pub(crate) fn checked(host: String, port: u16, auth: Vec<u8>) -> Result<Self> {
        Ok(Self(Proxy { host, port, auth }.checked()?))
    }
}
struct DirectGatewayState {
    child: GatewayChild,
    broker: Broker,
    healthy: bool,
    cleanup_failed: bool,
}
impl DirectGatewayState {
    fn healthy(&mut self, gate: &Gate) -> Result<bool> {
        if !self.healthy {
            return Ok(false);
        }
        let alive = self.child.alive();
        let broker_live = self
            .broker
            .thread
            .as_ref()
            .is_some_and(|t| !t.is_finished());
        if !matches!(alive, Ok(true)) || !broker_live {
            self.revoke(gate)?;
            return Ok(false);
        }
        Ok(true)
    }
    fn revoke(&mut self, gate: &Gate) -> Result<()> {
        // Same order as the existing helper: revoke all already-passed data
        // sockets before stopping the exact Go child and closing its broker.
        self.healthy = false;
        let off = gate.change(false, None);
        let child = self.child.close();
        self.broker.close();
        if let Err(e) = off.and(child) {
            self.cleanup_failed = true;
            return Err(e);
        }
        Ok(())
    }
}

pub(crate) struct DirectGatewayResource {
    gate: Gate,
    state: Arc<Mutex<DirectGatewayState>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    monitor: Option<thread::JoinHandle<()>>,
    closed: bool,
    cleanup_failed: bool,
}
impl DirectGatewayResource {
    #[cfg(test)] // only reviewed cache path is available outside synthetic tests
    pub(crate) fn start(
        transport: File,
        bin: File,
        ssh: u16,
        proxy: DirectProxyConfig,
        enabled: bool,
    ) -> Result<Self> {
        let binary = CachedBinary::open(bin)?;
        Self::start_pinned(transport, binary, ssh, proxy, enabled)
    }
    fn start_pinned(
        transport: File,
        binary: CachedBinary,
        ssh: u16,
        proxy: DirectProxyConfig,
        enabled: bool,
    ) -> Result<Self> {
        private_dir(&transport)?;
        let transport_path = path_of(&transport)?;
        if transport_path.parent() != Some(std::path::Path::new("/tmp").canonicalize()?.as_path())
            || !transport_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lyra-qc-"))
        {
            return Err(Error::UnsafeDirectory);
        }
        let path = transport_path.join("ethernet.sock");
        if fs::symlink_metadata(&path).is_ok() {
            return Err(Error::UnsafeDirectory);
        }
        let gate = Gate::new(proxy.0);
        if !enabled {
            gate.change(false, None)?;
        }
        let broker = Broker::start(&transport, gate.clone())?;
        let mut child = GatewayChild::spawn(&mut binary.command(&transport, ssh)?)?;
        binary.check()?;
        // Reuse the fixed readiness parser and deadline. This private local
        // socketpair is only cancellation during this synchronous startup;
        // it does not carry proxy/guest/owner instructions or a state pipe.
        let (_cancel, cancel_read) = UnixStream::pair()?;
        child.ready(cancel_read.as_raw_fd(), Duration::from_secs(10))?;
        let st = fs::symlink_metadata(path)?;
        if !st.file_type().is_socket() || st.uid() != unsafe { libc::geteuid() } {
            return Err(Error::UnsafeDirectory);
        }
        let state = Arc::new(Mutex::new(DirectGatewayState {
            child,
            broker,
            healthy: true,
            cleanup_failed: false,
        }));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let monitor_state = state.clone();
        let monitor_gate = gate.clone();
        let monitor_stop = stop.clone();
        let monitor = thread::Builder::new()
            .name("native-owner-gateway-watch".into())
            .spawn(move || {
                while !monitor_stop.load(Ordering::Acquire) {
                    match monitor_state.lock() {
                        Ok(mut s) => {
                            if !matches!(s.healthy(&monitor_gate), Ok(true)) {
                                break;
                            }
                        }
                        Err(_) => {
                            let _ = monitor_gate.change(false, None);
                            break;
                        }
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            })?;
        Ok(Self {
            gate,
            state,
            stop,
            monitor: Some(monitor),
            closed: false,
            cleanup_failed: false,
        })
    }
    pub(crate) fn ready(&self) -> Result<bool> {
        if self.closed {
            return Ok(false);
        }
        self.state
            .lock()
            .map_err(|_| invalid())?
            .healthy(&self.gate)
    }
    pub(crate) fn enabled(&self) -> Result<bool> {
        if !self.ready()? {
            return Ok(false);
        }
        Ok(self.gate.0.lock().map_err(|_| invalid())?.enabled)
    }
    #[allow(dead_code)] // future real owner integration; no enable route in disabled fixture
    pub(crate) fn set_enabled(&self, enabled: bool) -> Result<()> {
        let mut s = self.state.lock().map_err(|_| invalid())?;
        if self.closed || !s.healthy(&self.gate)? {
            return Err(Error::Project("Gateway unavailable"));
        }
        self.gate.change(enabled, None)
    }
    #[allow(dead_code)] // future real owner integration; fixture never changes upstream
    pub(crate) fn replace_disabled(&self, proxy: DirectProxyConfig) -> Result<()> {
        let mut s = self.state.lock().map_err(|_| invalid())?;
        if self.closed || !s.healthy(&self.gate)? {
            return Err(Error::Project("Gateway unavailable"));
        }
        self.gate.change(false, Some(proxy.0))
    }
    pub(crate) fn close(&mut self) -> Result<()> {
        if self.closed {
            return if self.cleanup_failed {
                Err(Error::Project("Gateway cleanup uncertain"))
            } else {
                Ok(())
            };
        }
        self.closed = true;
        // Uncertainty is sticky even if closing revokes all access but then
        // encounters a gate, monitor, child or state-lock failure. Only the
        // complete successful cleanup path may return an idempotent Ok.
        self.cleanup_failed = true;
        self.stop.store(true, Ordering::Release);
        let off = self.gate.change(false, None);
        let joined = self
            .monitor
            .take()
            .map(|t| t.join())
            .transpose()
            .map_err(|_| invalid());
        let mut state = self.state.lock().map_err(|_| invalid())?;
        let closed = if state.healthy {
            state.revoke(&self.gate)
        } else if state.cleanup_failed {
            Err(Error::Project("Gateway cleanup uncertain"))
        } else {
            Ok(())
        };
        let result = off.and(joined.map(|_| ())).and(closed);
        if result.is_ok() {
            self.cleanup_failed = false;
        }
        result
    }
}
impl Drop for DirectGatewayResource {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod direct_gateway_tests {
    use super::*;
    use std::{os::unix::fs::DirBuilderExt, path::Path};
    struct Fx(PathBuf);
    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn fixture() -> (Fx, PathBuf, PathBuf) {
        let source = PathBuf::from(
            std::env::var_os("LYRA_DIRECT_GATEWAY_CACHE_BIN").expect("authorized cached gateway"),
        );
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let root = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("lyra-qc-{}", crate::hex(&nonce)));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let fx = Fx(root.clone());
        let bin = root.join("bin");
        fs::DirBuilder::new().mode(0o700).create(&bin).unwrap();
        fs::copy(source, bin.join("lyra-gateway")).unwrap();
        fs::set_permissions(bin.join("lyra-gateway"), fs::Permissions::from_mode(0o700)).unwrap();
        (fx, root, bin)
    }
    #[test]
    #[ignore = "requires explicit existing cached Go executable; no guest/network traffic"]
    fn direct_disabled_gateway_health_and_close() {
        let (_fx, root, bin) = fixture();
        let p = || DirectProxyConfig::checked("127.0.0.1".into(), 1, vec![]).unwrap();
        let mut g = DirectGatewayResource::start(
            File::open(&root).unwrap(),
            File::open(&bin).unwrap(),
            0,
            p(),
            false,
        )
        .unwrap();
        assert!(g.ready().unwrap());
        assert!(!g.enabled().unwrap());
        g.set_enabled(true).unwrap();
        assert!(g.enabled().unwrap());
        assert!(g.replace_disabled(p()).is_err());
        g.set_enabled(false).unwrap();
        g.replace_disabled(p()).unwrap();
        assert!(!g.enabled().unwrap());
        g.set_enabled(true).unwrap();
        assert!(g.gate.snapshot().is_some());
        // Only the exact owned disposable Go child is fault-injected; no VM
        // is connected and no Internet/guest socket is requested.
        {
            let mut s = g.state.lock().unwrap();
            s.child.0.kill().unwrap();
            s.child.0.wait().unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        // Observe the gate directly: no owner ready()/poll may perform
        // revocation on behalf of the asynchronous native health monitor.
        while g.gate.snapshot().is_some() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!g.enabled().unwrap());
        assert!(g.set_enabled(true).is_err());
        g.close().unwrap();
        g.close().unwrap(); // confirmed cleanup is idempotent
        assert!(!root.join("broker.sock").exists());
    }
    #[test]
    #[ignore = "requires explicit existing cached Go executable; no guest/network traffic"]
    fn direct_cleanup_uncertainty_is_sticky_after_actual_resource_failure() {
        for gate_failure in [false, true] {
            let (_fx, root, bin) = fixture();
            let mut resource = DirectGatewayResource::start(
                File::open(&root).unwrap(),
                File::open(&bin).unwrap(),
                0,
                DirectProxyConfig::checked("127.0.0.1".into(), 1, vec![]).unwrap(),
                false,
            )
            .unwrap();
            // Stop the real watchdog cleanly before injecting a local failure;
            // no guest, no network socket outside the private transport.
            resource.stop.store(true, Ordering::Release);
            resource.monitor.take().unwrap().join().unwrap();
            if gate_failure {
                let gate = resource.gate.clone();
                assert!(thread::spawn(move || {
                    let _lock = gate.0.lock().unwrap();
                    panic!("fixture injected gate-lock failure");
                })
                .join()
                .is_err());
            } else {
                resource.monitor = Some(thread::spawn(|| {
                    panic!("fixture injected monitor join failure")
                }));
            }
            assert!(resource.close().is_err());
            assert!(resource.close().is_err()); // never upgrade uncertainty to confirmed
            assert!(resource.close().is_err());
            assert!(!resource.ready().unwrap());
            assert!(resource.set_enabled(true).is_err());
            let mut state = resource.state.lock().unwrap();
            assert!(!state.child.alive().unwrap()); // exact disposable child still reaped
            assert!(state.broker.thread.is_none());
            assert!(!root.join("broker.sock").exists());
        }
    }
}
