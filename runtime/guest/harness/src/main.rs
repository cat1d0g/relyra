//! One pinned SSH operation. The host retains the original inode and mode.
#[cfg(target_os = "linux")]
mod linux;

use std::io;

const IMMUTABLE: u64 = 0x10;
type Identity = (u64, u32);

#[derive(Debug, PartialEq)]
enum Action {
    Inspect,
    Pause(Identity),
    Resume(Identity),
    Verify(Identity),
}

fn parse(args: &[String]) -> Option<(&str, Action)> {
    let name = args.first()?.as_str();
    if !matches!(name, "codex" | "agy" | "claude" | "opencode") {
        return None;
    }
    let action = match args {
        [_, op] if op == "inspect" => Action::Inspect,
        [_, op, ino, mode] => {
            let file: Identity = (ino.parse().ok()?, mode.parse().ok()?);
            if file.0 == 0 || file.1 > 0o777 || file.1 & 0o100 == 0 {
                return None;
            }
            match op.as_str() {
                "pause" => Action::Pause(file),
                "resume" => Action::Resume(file),
                "verify" => Action::Verify(file),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((name, action))
}

trait Cli {
    fn identity(&self) -> io::Result<Identity>;
    fn in_use(&self) -> io::Result<bool>;
    fn flags(&self) -> io::Result<u64>;
    fn set_flags(&self, flags: u64) -> io::Result<()>;
    fn chmod(&self, mode: u32) -> io::Result<()>;
}

#[derive(Debug, PartialEq)]
enum Error {
    Invalid,
    #[cfg(target_os = "linux")]
    PortBusy,
    Running,
}

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Invalid
    }
}

fn apply(cli: &impl Cli, action: Action) -> Result<Option<Identity>, Error> {
    let (inode, mode) = cli.identity()?;
    let flags = cli.flags()?;
    let locked = flags & IMMUTABLE != 0;
    let (saved, original) = match action {
        Action::Inspect => {
            if mode & 0o100 == 0 || locked {
                return Err(Error::Invalid);
            }
            if cli.in_use()? {
                return Err(Error::Running);
            }
            return Ok(Some((inode, mode)));
        }
        Action::Pause(file) | Action::Verify(file) | Action::Resume(file) => file,
    };
    if inode != saved || (mode != 0 && mode != original) {
        return Err(Error::Invalid);
    }
    if matches!(action, Action::Resume(_)) {
        if locked {
            cli.set_flags(flags & !IMMUTABLE)?;
        }
        cli.chmod(original)?;
    } else {
        if matches!(action, Action::Pause(_)) && !locked {
            if cli.in_use()? {
                return Err(Error::Running);
            }
            cli.chmod(0)?;
            if cli.set_flags(flags | IMMUTABLE).is_err() {
                cli.chmod(original)?;
                return Err(Error::Invalid);
            }
        }
        if cli.identity()? != (saved, 0) || cli.flags()? & IMMUTABLE == 0 {
            return Err(Error::Invalid);
        }
    }
    Ok(None)
}

#[cfg(target_os = "linux")]
fn main() {
    match linux::run() {
        Ok(Some((ino, mode))) => println!("[{ino},{mode}]"),
        Ok(None) => println!("true"),
        Err(error) => std::process::exit(match error {
            Error::PortBusy => 20,
            Error::Running => 21,
            Error::Invalid => 1,
        }),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(1)
}

#[cfg(test)]
mod tests;
