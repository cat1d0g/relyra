//! Fixed Linux virtio character device adapter. The checks prevent accidental
//! access to any other device; guest root is not an authority boundary. The
//! owner independently pins the real VM/project attachment and its lifetime.
use super::{canonical_device_name, serve};
use std::{
    cell::Cell,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
const PORT: &str = "/dev/virtio-ports/org.lyra.shell-proposal";
const NAME: &str = "org.lyra.shell-proposal";
const TIMEOUT: Duration = Duration::from_secs(6);
fn unavailable() -> io::Error {
    io::ErrorKind::NotConnected.into()
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.rdev() == b.rdev()
        && a.uid() == b.uid()
        && a.mode() == b.mode()
}
fn named(path: &Path) -> io::Result<Metadata> {
    let m = fs::symlink_metadata(path)?;
    if !m.file_type().is_char_device() || m.uid() != 0 {
        return Err(unavailable());
    }
    Ok(m)
}
fn attribute(path: &Path) -> io::Result<String> {
    let mut s = String::new();
    File::open(path)?.take(129).read_to_string(&mut s)?;
    if s.len() > 128 {
        return Err(unavailable());
    }
    Ok(s)
}
fn verify(path: &Path, expected: &Metadata) -> io::Result<()> {
    let leaf = canonical_device_name(path).ok_or_else(unavailable)?;
    if fs::canonicalize(PORT)? != path || !same(&named(path)?, expected) {
        return Err(unavailable());
    }
    let sysfs = Path::new("/sys/class/virtio-ports").join(leaf);
    let device = expected.rdev();
    if attribute(&sysfs.join("name"))? != format!("{NAME}\n")
        || attribute(&sysfs.join("dev"))?
            != format!("{}:{}\n", libc::major(device), libc::minor(device))
    {
        return Err(unavailable());
    }
    Ok(())
}
struct TimedPort {
    file: File,
    path: PathBuf,
    identity: Metadata,
    deadline: Rc<Cell<Instant>>,
}
impl TimedPort {
    fn open(deadline: Rc<Cell<Instant>>) -> io::Result<Self> {
        let path = fs::canonicalize(PORT)?;
        canonical_device_name(&path).ok_or_else(unavailable)?;
        let identity = named(&path)?;
        verify(&path, &identity)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NOCTTY)
            .open(&path)?;
        if !same(&file.metadata()?, &identity) {
            return Err(unavailable());
        }
        verify(&path, &identity)?;
        Ok(Self {
            file,
            path,
            identity,
            deadline,
        })
    }
    fn wait(&self, events: i16) -> io::Result<()> {
        loop {
            // Recheck the named physical character node. Never reopen or
            // change path if the device or its symlink is replaced.
            verify(&self.path, &self.identity)?;
            if !same(&self.file.metadata()?, &self.identity) {
                return Err(unavailable());
            }
            let remaining = self
                .deadline
                .get()
                .checked_duration_since(Instant::now())
                .ok_or(io::ErrorKind::TimedOut)?;
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let ms = (remaining.as_millis() + 1).min(i32::MAX as u128) as i32;
            let mut fd = libc::pollfd {
                fd: self.file.as_raw_fd(),
                events,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut fd, 1, ms) };
            if rc < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if rc == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if Instant::now() >= self.deadline.get() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if fd.revents & events != 0 {
                return Ok(());
            }
            if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                return Err(unavailable());
            }
        }
    }
}
impl Read for TimedPort {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            self.wait(libc::POLLIN)?;
            match self.file.read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                r => return r,
            }
        }
    }
}
impl Write for TimedPort {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            self.wait(libc::POLLOUT)?;
            match self.file.write(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                r => return r,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        if Instant::now() >= self.deadline.get() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            self.file.flush()
        }
    }
}
/// Foreground entry only. No options, local listener, network or boot service.
pub fn run_fixed_cli() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve(&mut stdin.lock(), &mut stdout.lock(), || {
        let deadline = Rc::new(Cell::new(Instant::now()));
        let port = TimedPort::open(deadline.clone())?;
        Ok((port, move || deadline.set(Instant::now() + TIMEOUT)))
    })
}
