//! Native owner and its pinned offline distribution.
#[cfg(unix)]
mod cache_status;
#[cfg(unix)]
mod desktop_authority;
#[cfg(unix)]
mod disk_jobs;
#[cfg(unix)]
mod disk_provision;
mod dispatch_layout;
#[cfg(test)]
mod dispatch_jobs;
mod error;
#[cfg(unix)]
mod harness_policy;
mod http;
#[cfg(unix)]
mod skills_bridge;
#[cfg(unix)]
mod launcher_supervisor;
#[cfg(unix)]
mod mcp_json;
#[cfg(unix)]
mod mcp_schema;
mod mcp_registry;
#[cfg(unix)]
mod operation_busy;
#[cfg(unix)]
mod owner;
mod projects;
#[cfg(unix)]
mod provision;
mod qmp_registry;
#[cfg(unix)]
mod release_bundle;

#[cfg(unix)]
mod shell_scope;
#[cfg(unix)]
mod skill_import_jobs;
#[cfg(unix)]
mod skill_metadata;
#[cfg(unix)]
mod skill_zip;
mod state;
mod strict_json;
#[cfg(unix)]
mod toolchain_registry;
#[cfg(unix)]
mod transparent_gateway;
mod vm_registry;
mod worktrees;

use error::{Error, Result};

use std::path::PathBuf;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(result, "{b:02x}").unwrap();
    }
    result
}
fn binary(target: &lyra_runtime_core::HostTarget) -> Result<PathBuf> {
    let name = format!(
        "qemu-system-{}{}",
        target.guest_arch,
        if cfg!(windows) { ".exe" } else { "" }
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Finder-launched .command can inherit only the stock system PATH.
    // Recognize the standard Homebrew install locations as the image tool does.
    let mut directories = std::env::split_paths(&path).collect::<Vec<_>>();
    if cfg!(target_os = "macos") {
        directories.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    }
    for dir in directories {
        let candidate = dir.join(&name);
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if std::fs::metadata(&candidate)?.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Ok(std::fs::canonicalize(candidate)?);
        }
    }
    Err(Error::Project("QEMU not installed"))
}
fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args
        .next()
        .and_then(|v| v.into_string().ok())
        .ok_or(Error::Invalid)?;
    match command.as_str() {
        #[cfg(unix)]
        "build-distribution" => release_bundle::distribution::build_cli(args.collect())?,
        #[cfg(target_os = "macos")]
        "install-layout" => release_bundle::distribution::layout::install_cli(args.collect())?,
        #[cfg(target_os = "macos")]
        "release-update" => release_bundle::update::cli(args.collect())?,
        #[cfg(unix)]
        "guest-pack-build" | "guest-pack-verify" | "guest-base-prepare" | "guest-base-fetch" =>
            release_bundle::guest_pack::cli(&command, args.collect())?,
        #[cfg(unix)]
        "guest-paseo-prepare" => release_bundle::paseo_pack::cli(args.collect())?,
        #[cfg(unix)]
        "netro-cache-prepare" => release_bundle::netro_pack::cli(args.collect())?,
        #[cfg(unix)]
        "build-bundle" => release_bundle::build_local_cli(args.collect())?,
        #[cfg(unix)]
        "launch" => launcher_supervisor::local::launch(args.collect())?,
        #[cfg(unix)]
        "recover-local" => launcher_supervisor::local::recover_local(args.collect())?,
        #[cfg(unix)]
        "supervise" => launcher_supervisor::local::supervise(args.collect())?,
        #[cfg(unix)]
        "serve" => {
            let root = PathBuf::from(args.next().ok_or(Error::Invalid)?);
            let source = PathBuf::from(args.next().ok_or(Error::Invalid)?);
            let home = PathBuf::from(args.next().ok_or(Error::Invalid)?);
            let protected = PathBuf::from(args.next().ok_or(Error::Invalid)?);
            let assets = PathBuf::from(args.next().ok_or(Error::Invalid)?);
            let port = args
                .next()
                .and_then(|s| s.into_string().ok())
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or(Error::Invalid)?;
            if args.next().is_some() {
                return Err(Error::Invalid);
            }
            let lease = launcher_supervisor::OwnerLease::inherited()?;
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(http::serve_local(
                    &root, &source, &home, &protected, assets, port, lease,
                ))?;
        }
        _ => return Err(Error::Invalid),
    }
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        // Never log state contents, tokens, paths or inherited requests.
        eprintln!("{}", error.message());
        if let Error::Io(error) = error {
            let _ = error.kind();
        }
        std::process::exit(1);
    }
}
