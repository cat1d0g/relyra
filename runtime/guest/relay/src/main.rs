#[cfg(target_os = "linux")]
mod daemon;
#[cfg(target_os = "linux")]
mod proxy;
mod manifest;
mod wire;

#[cfg(target_os = "linux")]
fn main() {
    if std::env::args_os().nth(1).is_some_and(|a| a=="--shell-proposal-session") {
        if std::env::args_os().count()!=2 {
            eprintln!("Host Shell proposal session accepts no arguments");
            std::process::exit(64);
        }
        std::process::exit(if lyra_mounts::vm_shell_proposal::client::run_fixed_cli().is_ok(){0}else{1});
    }
    if std::env::args_os().nth(1).is_some_and(|a|a=="--approved-proxy") {
        std::process::exit(if proxy::run().is_ok(){0}else{1});
    }
    if let Err(error) = daemon::run() {
        if !wire::stopping() {
            daemon::failed();
            eprintln!("Guest file relay: {error}");
            std::process::exit(1)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Guest FUSE relay requires Linux");
    std::process::exit(1);
}
