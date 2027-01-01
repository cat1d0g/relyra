use super::{apply, parse, Cli, Error, Identity};
use std::ffi::CStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::size_of_val;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

fn checked(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

// Bind without listening, just as the previous maintenance command did.
fn guard() -> Result<File, Error> {
    let fd =
        checked(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) })?;
    let socket = unsafe { File::from_raw_fd(fd) };
    let yes: libc::c_int = 1;
    let addr = libc::sockaddr_in {
        sin_family: libc::AF_INET as _,
        sin_port: 6767u16.to_be(),
        sin_addr: libc::in_addr {
            s_addr: u32::from_ne_bytes([127, 0, 0, 1]),
        },
        sin_zero: [0; 8],
    };
    unsafe {
        checked(libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&yes as *const libc::c_int).cast(),
            size_of_val(&yes) as _,
        ))?;
        checked(libc::bind(
            fd,
            (&addr as *const libc::sockaddr_in).cast(),
            size_of_val(&addr) as _,
        ))
        .map_err(|_| Error::PortBusy)?;
    }
    Ok(socket)
}

fn child(dir: &File, name: &CStr, flags: i32) -> io::Result<File> {
    let fd = checked(unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })?;
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_cli(home: &Path, name: &str, uid: u32) -> Result<File, Error> {
    let directory = libc::O_DIRECTORY | libc::O_RDONLY;
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(directory | libc::O_NOFOLLOW)
        .open(home)?;
    let local = child(&root, c".local", directory)?;
    let bin = child(&local, c"bin", directory)?;
    let name = std::ffi::CString::new(name).map_err(|_| Error::Invalid)?;
    // Pin without opening a device or FIFO, then reopen only this verified inode.
    let pinned = child(&bin, &name, libc::O_PATH)?;
    let meta = pinned.metadata()?;
    if !meta.is_file()
        || meta.uid() != uid
        || meta.dev() != root.metadata()?.dev()
        || meta.nlink() != 1
        || meta.mode() & 0o7000 != 0
    {
        return Err(Error::Invalid);
    }
    let file = File::open(format!("/proc/self/fd/{}", pinned.as_raw_fd()))?;
    let current = file.metadata()?;
    if (meta.dev(), meta.ino()) != (current.dev(), current.ino()) {
        return Err(Error::Invalid);
    }
    Ok(file)
}

impl Cli for File {
    fn identity(&self) -> io::Result<Identity> {
        let meta = self.metadata()?;
        Ok((meta.ino(), meta.mode() & 0o7777))
    }

    fn chmod(&self, mode: u32) -> io::Result<()> {
        self.set_permissions(fs::Permissions::from_mode(mode))
    }

    fn in_use(&self) -> io::Result<bool> {
        let file = self.metadata()?;
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            if !entry.file_name().as_encoded_bytes()[0].is_ascii_digit() {
                continue;
            }
            match fs::metadata(entry.path().join("exe")) {
                Ok(m) if (m.dev(), m.ino()) == (file.dev(), file.ino()) => return Ok(true),
                Ok(_) => (),
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    fn flags(&self) -> io::Result<u64> {
        let mut flags = 0u64;
        // FS_IOC_GETFLAGS / SETFLAGS on the two supported 64-bit Linux targets.
        checked(unsafe {
            libc::ioctl(self.as_raw_fd(), 0x80086601u32 as _, &mut flags as *mut u64)
        })?;
        Ok(flags)
    }

    fn set_flags(&self, flags: u64) -> io::Result<()> {
        checked(unsafe {
            libc::ioctl(self.as_raw_fd(), 0x40086602u32 as _, &flags as *const u64)
        })?;
        Ok(())
    }
}

pub(super) fn run() -> Result<Option<Identity>, Error> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (name, action) = parse(&args).ok_or(Error::Invalid)?;
    let uid = std::env::var("SUDO_UID")
        .ok()
        .and_then(|v| v.parse().ok())
        .ok_or(Error::Invalid)?;
    let _guard = guard()?;
    let file = open_cli(Path::new("/home/ubuntu"), name, uid)?;
    apply(&file, action)
}

#[test]
fn pinned_cli_does_not_follow_links_or_replace_bytes() {
    use std::os::unix::fs::symlink;
    let home = std::env::temp_dir().join(format!("lyra-harness-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let cli = bin.join("opencode");
    fs::write(&cli, b"fixture").unwrap();
    let uid = cli.metadata().unwrap().uid();
    let file = open_cli(&home, "opencode", uid).unwrap();
    file.chmod(0o700).unwrap();
    assert_eq!(
        file.identity().unwrap(),
        (cli.metadata().unwrap().ino(), 0o700)
    );
    assert_eq!(fs::read(&cli).unwrap(), b"fixture");
    assert!(open_cli(&home, "opencode", uid ^ 1).is_err());
    symlink(&cli, bin.join("claude")).unwrap();
    assert!(open_cli(&home, "claude", uid).is_err());
    fs::hard_link(&cli, bin.join("agy")).unwrap();
    assert!(open_cli(&home, "opencode", uid).is_err());
    fs::remove_dir_all(home).unwrap();
}
