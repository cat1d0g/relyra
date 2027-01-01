//! Owner-reviewed sandboxed process group. Descendants inherit Seatbelt.
//! No ambient user files, direct project writes, network or implicit retry.
//! Group cleanup is best effort for a detached descendant, not global containment.
use super::{close_extra_fds, Snapshot, POISONED, PROFILE};
use crate::error::{Error, Result};
use crate::launcher_supervisor::{group_listing, prove_zombies};
use crate::toolchain_registry::Grant;
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{atomic::Ordering, mpsc},
    time::{Duration, Instant},
};
const FAILED: Error = Error::Project("Запуск в изоляции недоступен. Повтор не выполнялся.");
pub(crate) const SECONDS: u64 = 8;
pub(crate) const LIMIT: usize = 65536;
fn pipe(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(FAILED);
    }
    Ok(())
}
fn poll(r: &mut impl Read, buf: &mut Vec<u8>) -> Result<bool> {
    let mut data = [0; 8192];
    match r.read(&mut data) {
        Ok(0) => Ok(true),
        Ok(n) => {
            buf.extend_from_slice(&data[..n]);
            Ok(false)
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(FAILED),
    }
}
// After reap, only buffered data and EOF are expected on a nonblocking pipe.
// Never publish trailing bytes or wait indefinitely for an unexpected writer.
fn drained(r: &mut impl Read) -> bool {
    let mut discard = [0; 8192];
    for _ in 0..128 {
        match r.read(&mut discard) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
    false
}
fn display(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .chars()
        .map(|c| {
            if c.is_control() && !matches!(c, '\n' | '\t')
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            {
                '�'
            } else {
                c
            }
        })
        .collect()
}
// Do not acknowledge cancellation until any staging files have been removed.
fn cleanup(snapshot: &Snapshot) -> Result<()> {
    if snapshot.verify().is_err() || std::fs::remove_dir_all(&snapshot.path).is_err() {
        POISONED.store(true, Ordering::Release);
        return Err(Error::Project(
            "Не подтверждена очистка временных файлов. Запуск заблокирован.",
        ));
    }
    Ok(())
}
// Keep the direct leader unreaped while checking and signalling its group.
// This prevents accidentally signalling a recycled PGID. Never enumerate
// or kill guessed descendants outside this exact owned group.
fn exit_record(child: &Child) -> Result<Option<(i32, i32)>> {
    let pid = child.id() as libc::pid_t;
    for _ in 0..8 {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::waitid(
                libc::P_PID,
                pid as _,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        } == 0
        {
            let got = unsafe { info.si_pid() };
            return if got == 0 {
                Ok(None)
            } else if got == pid {
                Ok(Some((info.si_code, unsafe { info.si_status() })))
            } else {
                Err(FAILED)
            };
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(FAILED);
        }
    }
    Err(FAILED)
}
fn group_dead(child: &Child, timeout: Duration) -> bool {
    exit_record(child).is_ok_and(|r| r.is_some())
        && group_listing(timeout)
            .is_some_and(|rows| prove_zombies(&rows, child.id() as libc::pid_t))
}
fn reap_group(child: &mut Child) -> Result<()> {
    let pid = child.id() as libc::pid_t;
    if pid <= 1 {
        return Err(FAILED);
    }
    let before = exit_record(child)?;
    let pgid = unsafe { libc::getpgid(pid) };
    if pgid != pid
        && !(before.is_some()
            && pgid < 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH))
    {
        return Err(FAILED);
    }
    // A leader that already exited can leave descendants in its PGID.
    // Send only while its direct Child is still pinned.
    if unsafe { libc::kill(-pid, libc::SIGKILL) } != 0 {
        let e = std::io::Error::last_os_error().raw_os_error();
        if e != Some(libc::ESRCH)
            && !(e == Some(libc::EPERM) && group_dead(child, Duration::from_secs(2)))
        {
            return Err(FAILED);
        }
    }
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(FAILED);
        }
        if group_dead(child, left.min(Duration::from_secs(1))) {
            child.wait().map_err(|_| FAILED)?;
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
}

// Codex Seatbelt-style inherited policy for Host Shell only. The fixed
// Rust version/check probes still use their original non-forking PROFILE.
// Permit platform tools and the exact reviewed executable plus disposable
// scratch executables. No inherited HOME/PATH, network or project writes.
pub(crate) fn approved_path(roots: &[Grant]) -> Result<String> {
    let mut dirs = Vec::<PathBuf>::new();
    let mut add = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    for candidate in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).take(256)
    {
        if !candidate.is_absolute() {
            continue;
        }
        let Ok(p) = candidate.canonicalize() else {
            continue;
        };
        if p.is_dir()
            && (p == Path::new("/usr/bin")
                || p == Path::new("/bin")
                || roots
                    .iter()
                    .any(|g| g.rights.execute && p.starts_with(&g.path)))
        {
            add(p);
        }
    }
    for g in roots.iter().filter(|g| g.rights.execute) {
        let bin = g.path.join("bin");
        if bin.canonicalize().is_ok_and(|p| p == bin) && bin.is_dir() {
            add(bin);
        }
        add(g.path.clone());
    }
    add(PathBuf::from("/usr/bin"));
    add(PathBuf::from("/bin"));
    std::env::join_paths(dirs)
        .map_err(|_| FAILED)?
        .into_string()
        .map_err(|_| FAILED)
}
fn host_profile(roots: &[Grant]) -> (String, Vec<String>) {
    let mut profile = format!(
        r#"{}
(allow process-fork)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow process-exec (subpath "/bin") (subpath "/usr/bin") (subpath (param "WORK")))
(allow file-read* file-test-existence file-read-metadata file-map-executable
  (subpath "/bin") (subpath "/usr/bin") (literal (param "TOOL")))
(allow file-write* (subpath (param "WORK")))
"#,
        PROFILE.replace("(deny process-fork)", "")
    );
    let mut parameters = Vec::new();
    let mut parents = std::collections::BTreeSet::new();
    for (i, g) in roots.iter().enumerate() {
        let n = format!("TREE{i}");
        parameters.push(format!("{n}={}", g.path.display()));
        profile.push_str(&format!(
            "(allow file-read* file-read-metadata file-test-existence (subpath (param \"{n}\")))\n"
        ));
        if g.rights.execute {
            profile.push_str(&format!(
                "(allow process-exec file-map-executable (subpath (param \"{n}\")))\n"
            ));
        }
        parents.extend(g.path.ancestors().skip(1).map(Path::to_owned));
    }
    for (i, p) in parents.iter().enumerate() {
        let n = format!("ANCESTOR{i}");
        parameters.push(format!("{n}={}", p.display()));
        profile.push_str(&format!(
            "(allow file-read-metadata file-test-existence (literal (param \"{n}\")))\n"
        ));
    }
    if !roots.is_empty() {
        // Retain narrow known credential-name exclusions even within an
        // explicitly approved tree. This is not a general secret detector.
        profile.push_str(r#"
(deny file-read* file-test-existence file-write* process-exec file-map-executable
 (regex #"/([.]ssh|[.]aws|[.]gnupg|[.]git|[.]codex|[.]kube|[.]netrc|[.]npmrc|[.]config|[.]env([.][^/]*)?|[Kk]eychains|id_rsa|id_ed25519)(/|$)")
 (regex #"[.](pem|key|p12|pfx)$"))
"#);
    }
    (profile, parameters)
}
fn before_spawn(
    stop: &mpsc::Receiver<mpsc::SyncSender<()>>,
    snapshot: Option<&Snapshot>,
) -> Result<Option<(Value, Option<Vec<u8>>)>> {
    let Ok(ack) = stop.try_recv() else {
        return Ok(None);
    };
    if let Some(snapshot) = snapshot {
        cleanup(snapshot)?;
    }
    let _ = ack.try_send(());
    Ok(Some((
        json!({"status":"cancelled","exit":null,"stdout":"","stderr":"","retry":false}),
        None,
    )))
}

pub(crate) fn run(
    system: Option<&Path>,
    args: &[String],
    files: &[(String, Vec<u8>)],
    stop: &mpsc::Receiver<mpsc::SyncSender<()>>,
    has_next: bool,
    roots: &[Grant],
    path: &str,
) -> Result<(Value, Option<Vec<u8>>)> {
    if !cfg!(target_os = "macos")
        || unsafe { libc::geteuid() } == 0
        || POISONED.load(Ordering::Acquire)
    {
        return Err(FAILED);
    }
    if let Some(result) = before_spawn(stop, None)? {
        return Ok(result);
    }
    let snapshot = Snapshot::new()?;
    for (name, data) in files {
        let path = snapshot.path.join(name);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(if name == "tool" { 0o500 } else { 0o400 })
            .open(path)?;
        file.write_all(data)?;
    }
    snapshot.verify()?;
    let local = snapshot.path.join("tool");
    let work = snapshot.path.join("work");
    std::fs::DirBuilder::new().mode(0o700).create(&work)?;
    let program = system.unwrap_or(&local);
    let mut cmd = Command::new("/usr/bin/sandbox-exec");
    let (profile, parameters) = host_profile(roots);
    for value in &parameters {
        cmd.args(["-D", value]);
    }
    cmd.args([
        "-D",
        &format!("SNAPSHOT={}", snapshot.path.display()),
        "-D",
        &format!("TOOL={}", program.display()),
        "-D",
        &format!("WORK={}", work.display()),
        "-p",
        &profile,
    ])
    .arg(program)
    .args(args)
    .env_clear()
    .env("LC_ALL", "C")
    .env("HOME", &work)
    .env("TMPDIR", &work)
    .env("PATH", path)
    .current_dir(&snapshot.path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    close_extra_fds(&mut cmd)?;
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            for (resource, limit) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_CPU, 6),
                (libc::RLIMIT_FSIZE, 128 * 1024 * 1024),
            ] {
                if libc::setrlimit(
                    resource,
                    &libc::rlimit {
                        rlim_cur: limit,
                        rlim_max: limit,
                    },
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    // A request sent during validation/staging must not be discarded. If it
    // arrives after this check, the existing live-child path owns the stop.
    if let Some(result) = before_spawn(stop, Some(&snapshot))? {
        return Ok(result);
    }
    let mut child = cmd.spawn().map_err(|_| FAILED)?;
    let mut streams = child.stdout.take().zip(child.stderr.take());
    let mut nonblocking = false;
    let mut cancelled = None;
    let result = (|| -> Result<_> {
        let (out, err) = streams.as_mut().ok_or(FAILED)?;
        pipe(out.as_raw_fd())?;
        pipe(err.as_raw_fd())?;
        nonblocking = true;
        let mut a = vec![];
        let mut b = vec![];
        let start = Instant::now();
        let (status, code) = loop {
            let eof = poll(out, &mut a)? & poll(err, &mut b)?;
            if a.len() + b.len() > LIMIT {
                break ("output_limit", None);
            }
            if let Some((kind, code)) = exit_record(&child)? {
                if eof {
                    break (
                        if kind == libc::CLD_EXITED && code == 0 {
                            "complete"
                        } else {
                            "failed"
                        },
                        (kind == libc::CLD_EXITED).then_some(code),
                    );
                }
                // A background descendant may keep the inherited pipes open.
                // Don't silently report success without EOF; timeout kills
                // the owned group and the caller receives no reusable receipt.
                if has_next {
                    if let Ok(ack) = stop.try_recv() {
                        cancelled = Some(ack);
                        break ("cancelled", None);
                    }
                }
            } else if let Ok(ack) = stop.try_recv() {
                cancelled = Some(ack);
                break ("cancelled", None);
            }
            if start.elapsed() > Duration::from_secs(SECONDS) {
                break ("timeout", None);
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        a.truncate(LIMIT);
        b.truncate(LIMIT - a.len());
        let view = json!({"status":status,"exit":code,"stdout":display(&a),"stderr":display(&b),"retry":false});
        Ok((view, (status == "complete").then_some(a)))
    })();
    if reap_group(&mut child).is_err() {
        POISONED.store(true, Ordering::Release);
        // Keep the unreaped direct identity pinned; do not publish output
        // or issue further signals after an uncertain group proof.
        std::mem::forget(child);
        std::mem::forget(snapshot);
        return Err(Error::Project(
            "Не подтверждена остановка группы Host Shell. Запуск заблокирован.",
        ));
    }
    let closed = nonblocking
        && streams
            .as_mut()
            .is_some_and(|(out, err)| drained(out) & drained(err));
    drop(streams);
    // Never publish output if cleanup is uncertain. Refuse later launches.
    cleanup(&snapshot)?;
    if !closed {
        POISONED.store(true, Ordering::Release);
        return Err(Error::Project(
            "Не подтверждено закрытие потоков команды. Запуск заблокирован.",
        ));
    }
    let result = result?;
    if let Some(ack) = cancelled {
        let _ = ack.try_send(());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_command_prestart_stop_cleans_snapshot_before_ack() {
        let snapshot = Snapshot::new().unwrap();
        std::fs::write(snapshot.path.join("fixture"), b"staged").unwrap();
        let (sender, stop) = mpsc::sync_channel(1);
        assert!(before_spawn(&stop, Some(&snapshot)).unwrap().is_none());
        let (ack, done) = mpsc::sync_channel(1);
        sender.send(ack).unwrap();
        let (view, receipt) = before_spawn(&stop, Some(&snapshot)).unwrap().unwrap();
        done.try_recv().unwrap();
        assert_eq!(view["status"], "cancelled");
        assert_eq!(view["exit"], Value::Null);
        assert!(receipt.is_none());
        assert!(!snapshot.path.exists());
        assert!(before_spawn(&stop, None).unwrap().is_none());
    }

    #[test]
    fn host_command_cancelled_before_staging_does_not_spawn() {
        if !cfg!(target_os = "macos") || unsafe { libc::geteuid() } == 0 {
            return;
        }
        let (sender, stop) = mpsc::sync_channel(1);
        let (ack, done) = mpsc::sync_channel(1);
        sender.send(ack).unwrap();
        let (view, receipt) = run(
            Some(Path::new("/non-existent-host-command-test")),
            &[],
            &[],
            &stop,
            false,
            &[],
            "/usr/bin:/bin",
        )
        .unwrap();
        done.try_recv().unwrap();
        assert_eq!(view["status"], "cancelled");
        assert!(receipt.is_none());
    }

    #[test]
    fn host_command_requires_eof_even_after_buffered_output() {
        let (mut reader, mut writer) = std::io::pipe().unwrap();
        pipe(reader.as_raw_fd()).unwrap();
        let held = writer.try_clone().unwrap();
        writer.write_all(b"buffered").unwrap();
        drop(writer);
        assert!(!drained(&mut reader));
        drop(held);
        assert!(drained(&mut reader));
    }

    #[test]
    fn host_command_trailing_bytes_are_discarded_on_close() {
        let (mut reader, mut writer) = std::io::pipe().unwrap();
        pipe(reader.as_raw_fd()).unwrap();
        writer.write_all(b"discard").unwrap();
        drop(writer);
        assert!(drained(&mut reader));
        assert!(drained(&mut reader));
    }
}
