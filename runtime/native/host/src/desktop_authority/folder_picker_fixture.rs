//! Explicit trusted-bundle-only stopped synthetic picker fixture. The
//! production/default owner never activates this backend. Same existing
//! owner gate and one FolderPicker lease, fixed local synthetic candidate
//! under exact private fixture/project; no real OS GUI, VM or path grant.
use super::{
    execute, ChoiceReply, ChoiceRequest, FolderPicker, Outcome, PickerMode, CANCELED, OUTPUT_ERROR,
};
use crate::{
    desktop_authority::{LocalGate, OwnerPermit},
    error::{Error, Result},
    state::StateRoot,
};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
const STALE: Error = Error::State("Synthetic folder chooser identity changed");
const DELAY: Duration = Duration::from_millis(1200);
const EXECUTE_DEADLINE: Duration = Duration::from_secs(2);
struct Directory {
    path: PathBuf,
    file: File,
    id: (u64, u64),
}
fn checked(path: &Path) -> Result<(u64, u64)> {
    if path.canonicalize()? != path {
        return Err(STALE);
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o7777 != 0o700 {
        return Err(STALE);
    }
    Ok((meta.dev(), meta.ino()))
}
impl Directory {
    fn open(path: &Path) -> Result<Self> {
        let id = checked(path)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)?;
        let result = Self {
            path: path.to_owned(),
            file,
            id,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        let meta = self.file.metadata()?;
        if checked(&self.path)? != self.id
            || !meta.is_dir()
            || meta.uid() != unsafe { libc::getuid() }
            || meta.mode() & 0o7777 != 0o700
            || (meta.dev(), meta.ino()) != self.id
        {
            return Err(STALE);
        }
        Ok(())
    }
}
/// Retained once by actual HTTP Owner (outside VM/index mutex), never
/// reachable from a guest/desktop endpoint. Constructor requires the
/// same trusted explicit private fixture state, independently checks the
/// actual fixed directory and does not create/open user-specified paths.
pub(crate) struct SyntheticPicker {
    picker: FolderPicker,
    state: Arc<StateRoot>,
    fixture: Directory,
    candidate: Directory,
    chosen: AtomicBool,
}
impl SyntheticPicker {
    pub(crate) fn open(gate: LocalGate, state: Arc<StateRoot>) -> Result<Self> {
        state.verify()?;
        let root = state.path();
        let fixture = root.parent().ok_or(STALE)?;
        if root.file_name().and_then(|n| n.to_str()) != Some("state")
            || fixture.parent() != Some(std::env::temp_dir().canonicalize()?.as_path())
            || !fixture
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("lyra-native-owner-fixture-"))
        {
            return Err(STALE);
        }
        let fixture = Directory::open(fixture)?;
        let candidate = Directory::open(&fixture.path.join("project"))?;
        let this = Self {
            picker: FolderPicker::new(gate, PickerMode::SyntheticFixture),
            state,
            fixture,
            candidate,
            chosen: AtomicBool::new(false),
        };
        this.verify()?;
        Ok(this)
    }
    fn verify(&self) -> Result<()> {
        self.state.verify()?;
        self.fixture.verify()?;
        self.candidate.verify()?;
        if self.state.path().parent() != Some(self.fixture.path.as_path())
            || self.candidate.path.parent() != Some(self.fixture.path.as_path())
            || self.candidate.path.file_name().and_then(|n| n.to_str()) != Some("project")
        {
            return Err(STALE);
        }
        Ok(())
    }
    pub(crate) fn choose(
        &self,
        request: ChoiceRequest,
        permit: OwnerPermit,
    ) -> Result<ChoiceReply> {
        // Same gate-bound one-shot owner admission, before even observing
        // private candidate. All checks/delay/child outside owner mutex.
        let lease = self.picker.reserve(request, permit)?;
        let outcome = self.run();
        lease.finish(outcome)
    }
    fn run(&self) -> Outcome {
        let selected = (|| -> Result<bool> {
            self.verify()?;
            let end = Instant::now() + DELAY;
            while Instant::now() < end {
                if self.picker.cancel.load(Ordering::Acquire) {
                    return Err(CANCELED);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            self.verify()?;
            Ok(!self.chosen.swap(true, Ordering::AcqRel))
        })();
        let first = match selected {
            Ok(first) => first,
            Err(e) => return Outcome::known(Err(e)),
        };
        let Some(path) = self.candidate.path.to_str() else {
            return Outcome::known(Err(OUTPUT_ERROR));
        };
        // Fixed synthetic child only. First admitted request prints the
        // independently pinned private fixture candidate, subsequent
        // request exercises existing nonzero/cancel behavior. No shell or
        // executable/arg comes from the HTTP request.
        let mut cmd = if first {
            let mut cmd = Command::new("/usr/bin/printf");
            cmd.args(["%s\\n", path]);
            cmd
        } else {
            Command::new("/usr/bin/false")
        };
        let mut outcome = execute(&mut cmd, &self.picker.cancel, EXECUTE_DEADLINE);
        if outcome.uncertain.is_none() {
            if let Err(e) = self.verify() {
                outcome.result = Err(e);
            } else if outcome.result.as_ref().is_ok_and(|reply| {
                if first {
                    reply.0 != path
                } else {
                    !reply.0.is_empty()
                }
            }) {
                outcome.result = Err(OUTPUT_ERROR);
            }
        }
        outcome
    }
    pub(crate) fn shutdown(&self) -> Result<()> {
        self.picker.shutdown()
    }
}
