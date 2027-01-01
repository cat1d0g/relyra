//! Bounded numeric CPU and RSS observations for the active VM set.
use std::collections::{BTreeMap, BTreeSet};
#[cfg(unix)]
use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "host-share", derive(serde::Serialize))]
pub struct Usage {
    pub cpu_percent: f64,
    pub rss_bytes: u64,
}
#[cfg(any(unix, test))]
fn numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
#[cfg(any(unix, test))]
fn cpu_number(s: &str) -> bool {
    let mut it = s.split('.');
    it.next().is_some_and(numeric) && it.next().is_none_or(numeric) && it.next().is_none()
}
#[cfg(any(unix, test))]
fn parse_usage(raw: &[u8], pids: &BTreeSet<u32>) -> BTreeMap<u32, Usage> {
    let mut rows = BTreeMap::new();
    for line in raw.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let mut fields = line.split_ascii_whitespace();
        let (Some(pid), Some(cpu), Some(rss)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if fields.next().is_some() || !numeric(pid) || !cpu_number(cpu) || !numeric(rss) {
            continue;
        }
        let (Ok(pid), Ok(cpu), Ok(rss)) =
            (pid.parse::<u32>(), cpu.parse::<f64>(), rss.parse::<u64>())
        else {
            continue;
        };
        if !pids.contains(&pid) || !cpu.is_finite() {
            continue;
        }
        if let Some(bytes) = rss.checked_mul(1024) {
            rows.insert(
                pid,
                Usage {
                    cpu_percent: cpu,
                    rss_bytes: bytes,
                },
            );
        }
    }
    rows
}
#[cfg(unix)]
pub fn sample_pids(pids: &BTreeSet<u32>) -> BTreeMap<u32, Usage> {
    const LIMIT: usize = 64 * 1024;
    if pids.is_empty()
        || pids.len() > 512
        || pids.iter().any(|v| *v <= 1)
        || !cfg!(any(target_os = "macos", target_os = "linux"))
    {
        return BTreeMap::new();
    }
    let arg = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let Ok(mut child) = Command::new("/bin/ps")
        .args(["-p", &arg, "-o", "pid=", "-o", "%cpu=", "-o", "rss="])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return BTreeMap::new();
    };
    let captured = (|| -> Option<Vec<u8>> {
        let mut out = child.stdout.take()?;
        let fd = out.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return None;
        }
        let end = Instant::now() + Duration::from_secs(1);
        let mut data = Vec::new();
        let mut buf = [0; 4096];
        loop {
            if Instant::now() >= end {
                return None;
            }
            match out.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if data.len() + n > LIMIT {
                        return None;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) =>
                {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(_) => return None,
            }
        }
        loop {
            if let Some(exit) = child.try_wait().ok()? {
                return exit.success().then_some(data);
            }
            if Instant::now() >= end {
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        }
    })();
    // Only the exact short-lived utility Child, never the sampled VM.
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    captured.map_or_else(BTreeMap::new, |raw| parse_usage(&raw, pids))
}
#[cfg(not(unix))]
pub fn sample_pids(_: &BTreeSet<u32>) -> BTreeMap<u32, Usage> {
    BTreeMap::new()
}

#[repr(C)]
pub struct Sample {
    pid: u32,
    cpu: f64,
    rss: u64,
}

/// # Safety
/// Caller holds its active VM set for this synchronous sample. Input and
/// output are separate, aligned arrays of at least count elements.
#[no_mangle]
pub unsafe extern "C" fn lyra_vm_usage(
    input: *const u32,
    count: usize,
    output: *mut Sample,
) -> usize {
    if input.is_null() || output.is_null() || count == 0 || count > 512 {
        return 0;
    }
    let pids = unsafe { std::slice::from_raw_parts(input, count) }
        .iter()
        .copied()
        .collect();
    let rows = sample_pids(&pids);
    let len = rows.len();
    for (i, (pid, usage)) in rows.into_iter().enumerate() {
        unsafe {
            output.add(i).write(Sample {
                pid,
                cpu: usage.cpu_percent,
                rss: usage.rss_bytes,
            })
        };
    }
    len
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn process_usage_parser_numeric_owned_only() {
        let pids = BTreeSet::from([10, 11, 12, 13]);
        let raw =
            b"10 2.5 32\n11 0 1\n12 NaN 12\n14 9.5 123\n13 1.0 18446744073709551615\n13 1e1 5\n";
        assert_eq!(
            parse_usage(raw, &pids),
            BTreeMap::from([
                (
                    10,
                    Usage {
                        cpu_percent: 2.5,
                        rss_bytes: 32768
                    }
                ),
                (
                    11,
                    Usage {
                        cpu_percent: 0.0,
                        rss_bytes: 1024
                    }
                )
            ])
        );
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn one_exact_synthetic_child_numeric_sample() {
        let mut child = Command::new("/bin/sleep")
            .arg("3")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let rows = sample_pids(&BTreeSet::from([pid]));
        let _ = child.kill();
        child.wait().unwrap();
        assert_eq!(rows.keys().copied().collect::<Vec<_>>(), vec![pid]);
        assert!(rows[&pid].cpu_percent.is_finite());
    }
}
