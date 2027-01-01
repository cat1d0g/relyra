use super::*;
use std::cell::Cell;

struct Fixture {
    mode: Cell<u32>,
    flags: Cell<u64>,
    busy: Cell<bool>,
    fail: Cell<bool>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            mode: Cell::new(0o751),
            flags: Cell::new(0x80000),
            busy: Cell::new(false),
            fail: Cell::new(false),
        }
    }
}

impl Cli for Fixture {
    fn identity(&self) -> io::Result<Identity> {
        Ok((42, self.mode.get()))
    }
    fn flags(&self) -> io::Result<u64> {
        Ok(self.flags.get())
    }
    fn set_flags(&self, flags: u64) -> io::Result<()> {
        if self.fail.get() {
            return Err(io::Error::other("ioctl failed"));
        }
        self.flags.set(flags);
        Ok(())
    }
    fn chmod(&self, mode: u32) -> io::Result<()> {
        self.mode.set(mode);
        Ok(())
    }
    fn in_use(&self) -> io::Result<bool> {
        Ok(self.busy.get())
    }
}

#[test]
fn retry_and_restore_exact_permissions() {
    let cli = Fixture::new();
    let saved = apply(&cli, Action::Inspect).unwrap().unwrap();
    assert_eq!(saved, (42, 0o751));
    assert!(apply(&cli, Action::Verify(saved)).is_err());
    cli.busy.set(true);
    assert_eq!(apply(&cli, Action::Inspect), Err(Error::Running));
    assert_eq!(apply(&cli, Action::Pause(saved)), Err(Error::Running));
    cli.busy.set(false);
    for _ in 0..2 {
        apply(&cli, Action::Pause(saved)).unwrap();
        assert_eq!(cli.mode.get(), 0);
        assert_eq!(cli.flags.get(), 0x80010);
        apply(&cli, Action::Verify(saved)).unwrap();
        assert!(apply(&cli, Action::Inspect).is_err());
        assert!(apply(&cli, Action::Resume((43, 0o751))).is_err());
    }
    for _ in 0..2 {
        apply(&cli, Action::Resume(saved)).unwrap();
        assert_eq!(cli.mode.get(), saved.1);
        assert_eq!(cli.flags.get(), 0x80000);
    }
}

#[test]
fn failed_lock_rolls_back_and_changed_mode_is_rejected() {
    let cli = Fixture::new();
    cli.fail.set(true);
    assert!(apply(&cli, Action::Pause((42, 0o751))).is_err());
    assert_eq!(cli.mode.get(), 0o751);
    assert!(apply(&cli, Action::Resume((42, 0o755))).is_err());
    assert_eq!(cli.mode.get(), 0o751);
}

#[test]
fn only_known_cli_actions_and_identities() {
    let parse_line = |s: &str| {
        let args: Vec<_> = s.split_whitespace().map(String::from).collect();
        parse(&args).map(|(_, action)| action)
    };
    assert_eq!(parse_line("agy inspect"), Some(Action::Inspect));
    assert_eq!(
        parse_line("opencode pause 18446744073709551615 64"),
        Some(Action::Pause((u64::MAX, 64)))
    );
    for bad in [
        "../codex inspect",
        "codex resume",
        "codex pause 0 64",
        "agy verify 1 63",
        "claude resume 2 576",
        "agy inspect 1 64",
        "codex other 1 64",
    ] {
        assert_eq!(parse_line(bad), None);
    }
}
