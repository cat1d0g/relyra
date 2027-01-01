//! Only temporary synthetic test children. Losing ability to prove ownership
//! retires the handle permanently: never signal or wait an uncertain PID.
use super::{Denied, Read};
use std::{
    io::{self, Read as _},
    os::fd::AsRawFd,
    process::{Child, ChildStdout, ExitStatus},
    sync::mpsc,
    time::{Duration, Instant},
};
pub(super) trait ChildOps {
    fn check(&mut self) -> io::Result<Option<ExitStatus>>;
    fn signal(&mut self) -> io::Result<()>;
}
impl ChildOps for Child {
    fn check(&mut self) -> io::Result<Option<ExitStatus>> {
        self.try_wait()
    }
    fn signal(&mut self) -> io::Result<()> {
        self.kill()
    }
}
pub(super) struct Lease<P: ChildOps> {
    pub(super) process: P,
    uncertain: bool,
    exit: Option<ExitStatus>,
    signalled: bool,
}
impl<P: ChildOps> Lease<P> {
    pub(super) fn new(process: P) -> Self {
        Self {
            process,
            uncertain: false,
            exit: None,
            signalled: false,
        }
    }
    fn poll(&mut self) -> Read<Option<ExitStatus>> {
        if self.uncertain {
            return Err(Denied);
        }
        if self.exit.is_some() {
            return Ok(self.exit);
        }
        match self.process.check() {
            Ok(s) => {
                self.exit = s;
                Ok(s)
            }
            Err(_) => {
                self.uncertain = true;
                Err(Denied)
            }
        }
    }
    pub(super) fn until(&mut self, end: Instant) -> Read<ExitStatus> {
        loop {
            if let Some(s) = self.poll()? {
                return Ok(s);
            }
            if Instant::now() >= end {
                return Err(Denied);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl<P: ChildOps> Drop for Lease<P> {
    fn drop(&mut self) {
        if self.uncertain || self.exit.is_some() || self.signalled {
            return;
        }
        // Fresh Ok(None) from this very child, not an earlier sample or a PID.
        if !matches!(self.poll(), Ok(None)) {
            return;
        }
        self.signalled = true;
        if self.process.signal().is_err() {
            self.uncertain = true;
            return;
        }
        // Bounded positive reap after a successful signal; an uncertain poll is
        // terminal and never followed by another signal/wait.
        if self.until(Instant::now() + Duration::from_secs(1)).is_err() {
            self.uncertain = true;
        }
    }
}
pub(super) fn output(
    mut pipe: ChildStdout,
    limit: usize,
    deadline: Instant,
) -> mpsc::Receiver<Read<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut collect = || -> Read<Vec<u8>> {
            let fd = pipe.as_raw_fd();
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                return Err(Denied);
            }
            let mut out = Vec::new();
            let mut b = [0_u8; 4096];
            while Instant::now() < deadline {
                match pipe.read(&mut b) {
                    Ok(0) => return Ok(out),
                    Ok(n) if n <= limit - out.len() => out.extend_from_slice(&b[..n]),
                    Ok(_) => return Err(Denied),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(4))
                    }
                    Err(_) => return Err(Denied),
                }
            }
            Err(Denied)
        };
        let _ = tx.send(collect());
    });
    rx
}
#[test]
fn explicit_job_status_test_harness_uncertain_child_is_never_signalled_or_polled_again() {
    use std::{
        collections::VecDeque,
        os::unix::process::ExitStatusExt,
        sync::{Arc, Mutex},
    };
    struct Fake {
        polls: VecDeque<io::Result<Option<ExitStatus>>>,
        counts: Arc<Mutex<(usize, usize)>>,
        allow_signal: bool,
    }
    impl ChildOps for Fake {
        fn check(&mut self) -> io::Result<Option<ExitStatus>> {
            self.counts.lock().unwrap().0 += 1;
            self.polls.pop_front().expect("unowned poll")
        }
        fn signal(&mut self) -> io::Result<()> {
            self.counts.lock().unwrap().1 += 1;
            assert!(self.allow_signal);
            Ok(())
        }
    }
    let counts = Arc::new(Mutex::new((0, 0)));
    {
        let mut p = Lease::new(Fake {
            polls: [Err(io::Error::from_raw_os_error(libc::ECHILD))].into(),
            counts: counts.clone(),
            allow_signal: false,
        });
        assert!(p.until(Instant::now()).is_err());
        assert!(p.until(Instant::now()).is_err());
    }
    assert_eq!(*counts.lock().unwrap(), (1, 0));
    let counts = Arc::new(Mutex::new((0, 0)));
    {
        let _p = Lease::new(Fake {
            polls: [Ok(None), Ok(Some(ExitStatus::from_raw(0)))].into(),
            counts: counts.clone(),
            allow_signal: true,
        });
    }
    assert_eq!(*counts.lock().unwrap(), (2, 1));
    let counts = Arc::new(Mutex::new((0, 0)));
    {
        let _p = Lease::new(Fake {
            polls: [Ok(None), Err(io::Error::from_raw_os_error(libc::ECHILD))].into(),
            counts: counts.clone(),
            allow_signal: true,
        });
    }
    assert_eq!(*counts.lock().unwrap(), (2, 1));
}
