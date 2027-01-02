//! Pinned native Runtime distribution and single-supervisor handoff.
use super::{
    snapshot::{ensure_directory, owner_paths, prepare_run, Snapshot},
    Supervisor, SupervisorLock,
};
use crate::{
    error::{Error, Result},
    owner::local_scope::{self, LocalScope},
    release_bundle::{Target, VerifiedBundle},
};
use std::{
    ffi::OsString,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
const PIN: &str = "LYRA_RUNTIME_BUNDLE_PIN";
fn plain_package(path: &Path, pin: &str) -> Result<VerifiedBundle> {
    let package = VerifiedBundle::verify_local(path, pin, Target::current()?)?;
    if package.has_gateway() || package.has_shell() || package.has_status_filter() {
        return Err(Error::Project(
            "Rust Runtime requires a plain verified owner bundle",
        ));
    }
    package.verify_current_executable()?;
    Ok(package)
}
fn port(value: &OsString) -> Result<u16> {
    value
        .to_str()
        .and_then(|v| v.parse().ok())
        .ok_or(Error::Invalid)
}
pub(crate) fn launch(args: Vec<OsString>) -> Result<()> {
    if args.len() != 4 {
        return Err(Error::Invalid);
    }
    let bundle = PathBuf::from(&args[0]);
    let pin = args[1].to_str().ok_or(Error::Invalid)?;
    let root = PathBuf::from(&args[2]);
    let _port = port(&args[3])?;
    let (home, protected) = owner_paths()?;
    local_scope::check_path(&root, &home, &protected, &bundle)?;
    if crate::state::overlap(&protected, &bundle)? {
        return Err(Error::Invalid);
    }
    let fresh = local_scope::preflight(&root)?;
    let mut guard = SupervisorLock::lock(&root)?;
    let package = plain_package(&bundle, pin)?;
    #[cfg(target_os = "macos")]
    if let Some(layout) =
        crate::release_bundle::distribution::layout::LayoutScope::detect(&root, &bundle)?
    {
        crate::release_bundle::update::verify_launch(&layout, pin)?;
    }
    match super::metadata_at(&guard.dir, super::MARKER) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            // Revalidate the exact state roster while holding admission.
            // Same-boot recovery requires explicit terminal confirmation and
            // a check for processes holding private runtime state.
            let scope = LocalScope::load(&root)?;
            scope.check_roster(false)?;
            super::recovery::recover_interactive(
                &mut guard,
                super::recovery::Boot::current().as_ref(),
            )?;
        }
        Err(e) => return Err(e.into()),
    }
    let scope = LocalScope::initialize(&root, &guard.dir, &guard.lock, fresh)?;
    guard.arm()?;
    let snapshot = prepare_run(&guard)?;
    let runtime = snapshot.run_path().join("runtime");
    let result = (|| -> Result<()> {
        package.materialize(&runtime)?;
        ensure_directory(&guard.dir, c"vms", true)?;
        let cache = ensure_directory(&guard.dir, c"cache", true)?;
        ensure_directory(&cache, c"images", true)?;
        guard.revalidate()?;
        scope.verify(&root)?;
        snapshot.check()?;
        let executable = runtime.join("native/lyra-runtime");
        let fd = guard.lock.as_raw_fd();
        let flags = super::rc(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
        let mut command = Command::new(&executable);
        command
            .arg("supervise")
            .arg(&root)
            .arg(&bundle)
            .arg(home)
            .arg(protected)
            .arg(runtime.join("ui"))
            .arg(&args[3])
            .env(super::LOCK_ENV, fd.to_string())
            .env(super::PID_ENV, std::process::id().to_string())
            .env(PIN, pin)
            .env_remove(super::LEASE_ENV)
            .env_remove("LYRA_QMP_SUPERVISOR_FD")
            .env_remove("LYRA_NATIVE_OWNER_FIXTURE_ROOT")
            .current_dir(&runtime);
        super::rc(unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) })?;
        let error = command.exec();
        let _ = super::rc(unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) });
        Err(error.into())
    })();
    snapshot.clear()?;
    guard.clear()?;
    result
}
/// Recover an existing verified installation without launching a new owner.
pub(crate) fn recover_local(args: Vec<OsString>) -> Result<()> {
    let [bundle, pin, root] = args.as_slice() else {
        return Err(Error::Invalid);
    };
    let bundle = PathBuf::from(bundle);
    let pin = pin.to_str().ok_or(Error::Invalid)?;
    let root = PathBuf::from(root);
    let (home, protected) = owner_paths()?;
    local_scope::check_path(&root, &home, &protected, &bundle)?;
    if crate::state::overlap(&protected, &bundle)? || local_scope::preflight(&root)? {
        return Err(Error::Invalid);
    }
    let mut guard = SupervisorLock::lock_impl(&root, false)?;
    let package = VerifiedBundle::verify_local(&bundle, pin, Target::current()?)?;
    if package.has_gateway() || package.has_shell() || package.has_status_filter() {
        return Err(Error::Invalid);
    }
    #[cfg(target_os = "macos")]
    if let Some(layout) =
        crate::release_bundle::distribution::layout::LayoutScope::detect(&root, &bundle)?
    {
        crate::release_bundle::update::verify_launch(&layout, pin)?;
    }
    let scope = LocalScope::load(&root)?;
    scope.check_roster(false)?;
    super::recovery::recover_interactive(&mut guard, super::recovery::Boot::current().as_ref())
}

/// Supervisor and owner independently verify the same private snapshot,
/// persistent storage class, current executable and pinned bundle before
/// touching state. No legacy fixture handoff or extra modes are accepted.
pub(crate) fn validate_current(
    root: &Path,
    source: &Path,
    home: &Path,
    protected: &Path,
    assets: &Path,
) -> Result<(LocalScope, VerifiedBundle)> {
    let (h, p) = owner_paths()?;
    if h != home || p != protected {
        return Err(Error::Invalid);
    }
    local_scope::check_path(root, home, protected, source)?;
    let scope = LocalScope::load(root)?;
    scope.check_roster(false)?;
    let pin = std::env::var(PIN).map_err(|_| Error::Invalid)?;
    let package = plain_package(assets.parent().ok_or(Error::Invalid)?, &pin)?;
    #[cfg(target_os = "macos")]
    crate::release_bundle::distribution::layout::LayoutScope::detect(root, source)?;
    Snapshot::validate(root, assets)?;
    Ok((scope, package))
}
pub(crate) fn supervise(args: Vec<OsString>) -> Result<()> {
    if args.len() != 6 {
        return Err(Error::Invalid);
    }
    let root = PathBuf::from(&args[0]);
    let source = PathBuf::from(&args[1]);
    let home = PathBuf::from(&args[2]);
    let protected = PathBuf::from(&args[3]);
    let assets = PathBuf::from(&args[4]);
    let _port = port(&args[5])?;
    let (scope, _) = validate_current(&root, &source, &home, &protected, &assets)?;
    let snapshot = Snapshot::validate(&root, &assets)?;
    let guard = SupervisorLock::inherit(&root)?;
    scope.verify(&root)?;
    let stop = super::install_stop_handlers()?;
    let mut command = Command::new(std::env::current_exe()?.canonicalize()?);
    command
        .arg("serve")
        .args(args)
        .current_dir(assets.parent().ok_or(Error::Invalid)?);
    let mut supervisor = Supervisor::start(guard, command)?;
    // Any abnormal owner/child outcome leaves durable recovery fence and
    // exact snapshot instead of declaring another controller safe.
    let status = supervisor.wait_with(stop, Duration::from_secs(180), true, || snapshot.clear())?;
    if !status.success() {
        return Err(Error::State("Rust Runtime owner stopped abnormally"));
    }
    Ok(())
}
