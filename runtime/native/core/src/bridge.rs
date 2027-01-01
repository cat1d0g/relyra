//! Connected guest request stream and one-shot approval mailbox. The mailbox
//! holds opaque host-prepared records; it never interprets a request or runs it.
//! C callers keep the bridge alive for every call, including concurrent reads.
use super::Stream;
use std::ffi::{CStr, CString};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::mem::ManuallyDrop;
use std::net::Shutdown;
use std::os::raw::c_char;
use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_REQUEST: usize = 16384;
const TICK: Duration = Duration::from_millis(500);
const WAIT: Duration = Duration::from_secs(75);
// An owner-authenticated picker can pause the ordinary review countdown once.
// A fresh review window after choosing never extends past the original offer's
// 240s hard limit (75 + 90 + 75); no expired ticket is ever revived.
const PICK_WAIT: Duration = Duration::from_secs(90);
const HARD_WAIT: Duration = Duration::from_secs(240);
#[derive(Clone, Copy, Eq, PartialEq)]
enum Picker {
    Available,
    Choosing,
    Used,
}
struct Reader {
    input: BufReader<Stream>,
    partial: Vec<u8>,
}
struct Pending {
    id: CString,
    token: CString,
    record: CString,
    deadline: Instant,
    hard_deadline: Instant,
    picker: Picker,
}
enum Slot {
    Idle,
    Waiting(Pending),
    Active(CString),
    Closed,
}
pub struct Bridge {
    socket: Stream,
    reader: Mutex<Reader>,
    ordinary_reader: Mutex<()>,
    #[cfg(all(unix, feature = "host-share"))]
    intake: Mutex<()>,
    writer: Mutex<()>,
    slot: Mutex<Slot>,
}
impl Bridge {
    fn new(socket: Stream) -> std::io::Result<Self> {
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(TICK))?;
        socket.set_write_timeout(Some(TICK))?;
        let input = BufReader::with_capacity(4096, socket.try_clone()?);
        Ok(Self {
            socket,
            reader: Mutex::new(Reader {
                input,
                partial: Vec::new(),
            }),
            ordinary_reader: Mutex::new(()),
            #[cfg(all(unix, feature = "host-share"))]
            intake: Mutex::new(()),
            writer: Mutex::new(()),
            slot: Mutex::new(Slot::Idle),
        })
    }
    fn close(&self) {
        *self.slot.lock().unwrap() = Slot::Closed;
        let _ = self.socket.shutdown(Shutdown::Both);
    }
    // Return a complete line, tick without discarding partial data, or EOF.
    fn next(reader: &mut Reader, out: &mut [u8]) -> i32 {
        loop {
            let buf = match reader.input.fill_buf() {
                Ok([]) => return -2,
                Ok(buf) => buf,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return -1
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return -2,
            };
            let lf = buf.iter().position(|&b| b == b'\n');
            let n = lf.unwrap_or(buf.len());
            if n > MAX_REQUEST - reader.partial.len() {
                return -2;
            }
            reader.partial.extend_from_slice(&buf[..n]);
            reader.input.consume(n + usize::from(lf.is_some()));
            if lf.is_some() {
                let len = reader.partial.len();
                out[..len].copy_from_slice(&reader.partial);
                reader.partial.clear();
                return len as i32;
            }
            // Return to the approval timer even when a peer trickles bytes without LF.
            return -1;
        }
    }
}

#[cfg(unix)]
fn connect_owner(path: &std::path::Path) -> std::io::Result<Bridge> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Stream::connect(path) {
            Ok(stream) => return Bridge::new(stream),
            Err(e)
                if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused)
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(e),
        }
    }
}

/// The ordinary controller provides its existing generation's private Unix
/// socket path; this only owns the transport connection and retry deadline.
#[cfg(unix)]
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_connect(
    path: *const u8,
    len: usize,
    out: &mut *mut Bridge,
) -> i32 {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};
    *out = ptr::null_mut();
    if path.is_null() || len == 0 || len > 4096 {
        return libc::EINVAL;
    }
    let raw = std::slice::from_raw_parts(path, len);
    if raw.contains(&0) {
        return libc::EINVAL;
    }
    match connect_owner(Path::new(OsStr::from_bytes(raw))) {
        Ok(b) => {
            *out = Box::into_raw(Box::new(b));
            0
        }
        Err(e) => e.raw_os_error().unwrap_or(libc::EIO),
    }
}

// Expiry is the existing ordinary response, with the exact Python ASCII
// wire representation for its validated 32-lowercase-hex request ID.
// Native fixtures continue using owner_expire and their own response shape.
impl Bridge {
    fn ordinary_expire(&self) {
        let Some(id) = self.owner_expire() else {
            return;
        };
        let raw = id.as_bytes();
        if raw.len() != 32
            || !raw
                .iter()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            self.close();
            return;
        }
        let mut wire = Vec::with_capacity(150);
        wire.extend_from_slice(b"{\"id\": \"");
        wire.extend_from_slice(raw);
        wire.extend_from_slice(b"\", \"stdout\": \"\", \"stderr\": \"Approval expired\", \"exit\": 126, \"truncated\": false}\n");
        let _ = self.owner_write(&wire);
    }

    fn ordinary_run(&self, mut accept: impl FnMut(&[u8]) -> bool) -> bool {
        // Only one ordinary reader may hold the loop. The synchronous host
        // callback is the existing sole request validation/service adapter.
        let Ok(_reader) = self.ordinary_reader.try_lock() else {
            return false;
        };
        let mut line = [0; MAX_REQUEST];
        while self.owner_state() != OwnerBridgeState::Closed {
            self.ordinary_expire();
            if self.owner_state() == OwnerBridgeState::Closed {
                break;
            }
            match self.owner_read(&mut line) {
                OwnerBridgeRead::Tick => (),
                OwnerBridgeRead::Closed => break,
                OwnerBridgeRead::Record(n) => {
                    if self.owner_state() == OwnerBridgeState::Closed || !accept(&line[..n]) {
                        break;
                    }
                }
            }
        }
        self.owner_close();
        true
    }
}

#[no_mangle]
pub extern "C" fn lyra_bridge_expire_reply(b: &Bridge) {
    b.ordinary_expire()
}

/// The caller retains the Bridge and callback for the entire synchronous
/// run. Callback input bytes are borrowed only until that call returns.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_run(
    b: &Bridge,
    accept: Option<unsafe extern "C" fn(*const u8, usize) -> u8>,
) -> bool {
    let Some(accept) = accept else { return false };
    b.ordinary_run(|line| accept(line.as_ptr(), line.len()) == 1)
}

// fd belongs to the caller. Clone it before returning; do not close its handle.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_new(fd: usize) -> *mut Bridge {
    #[cfg(unix)]
    let stream = {
        use std::os::fd::FromRawFd;
        let Ok(raw) = i32::try_from(fd) else {
            return ptr::null_mut();
        };
        ManuallyDrop::new(Stream::from_raw_fd(raw))
    };
    #[cfg(windows)]
    let stream = {
        use std::os::windows::io::FromRawSocket;
        ManuallyDrop::new(Stream::from_raw_socket(fd as _))
    };
    stream
        .try_clone()
        .and_then(Bridge::new)
        .map(|b| Box::into_raw(Box::new(b)))
        .unwrap_or(ptr::null_mut())
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_drop(b: *mut Bridge) {
    drop(Box::from_raw(b));
}
#[no_mangle]
pub extern "C" fn lyra_bridge_close(b: &Bridge) {
    b.owner_close();
}
#[no_mangle]
pub extern "C" fn lyra_bridge_state(b: &Bridge) -> i32 {
    match b.owner_state() {
        OwnerBridgeState::Idle => 0,
        OwnerBridgeState::Closed => -1,
        OwnerBridgeState::Pending => 1,
    }
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_read(b: &Bridge, out: *mut u8, cap: usize) -> i32 {
    if cap != MAX_REQUEST || out.is_null() {
        return -2;
    }
    let Ok(_reader) = b.ordinary_reader.try_lock() else {
        return -2;
    };
    match b.owner_read(&mut *out.cast::<[u8; MAX_REQUEST]>()) {
        OwnerBridgeRead::Closed => -2,
        OwnerBridgeRead::Tick => -1,
        OwnerBridgeRead::Record(n) => n as i32,
    }
}
// Host supplies an already serialized reply including its newline.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_write(b: &Bridge, data: *const u8, len: usize) {
    let _ = b.owner_write(std::slice::from_raw_parts(data, len));
}
// Inputs are non-null, NUL-terminated host strings. JSON contains no raw NUL.
// token is supplied only by the host CSPRNG, never by the guest.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_offer(
    b: &Bridge,
    id: *const c_char,
    token: *const c_char,
    record: *const c_char,
) -> bool {
    b.owner_offer(
        CStr::from_ptr(id),
        CStr::from_ptr(token),
        CStr::from_ptr(record),
    )
}
// These owner-only operations take the same private token as owner_view. No
// guest request or arbitrary duration is accepted by the bridge.
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_picker_begin(b: &Bridge, token: *const c_char) -> bool {
    !token.is_null() && b.owner_picker_begin(CStr::from_ptr(token))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_picker_end(b: &Bridge, token: *const c_char) -> bool {
    !token.is_null() && b.owner_picker_end(CStr::from_ptr(token))
}
#[no_mangle]
pub extern "C" fn lyra_bridge_expire(b: &Bridge) -> *mut c_char {
    b.owner_expire().map_or(ptr::null_mut(), CString::into_raw)
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_view(
    b: &Bridge,
    token: *const c_char,
    remaining: *mut u64,
) -> *mut c_char {
    let token = if token.is_null() {
        None
    } else {
        Some(CStr::from_ptr(token))
    };
    b.owner_view(token, remaining.as_mut())
        .map_or(ptr::null_mut(), CString::into_raw)
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_finish(b: &Bridge, id: *const c_char) -> bool {
    b.owner_finish(CStr::from_ptr(id))
}
#[no_mangle]
pub unsafe extern "C" fn lyra_bridge_string_drop(s: *mut c_char) {
    drop(CString::from_raw(s));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    fn channel() -> (Bridge, Stream) {
        let (a, b) = Stream::pair().unwrap();
        (Bridge::new(a).unwrap(), b)
    }
    #[test]
    fn ordinary_expiry_writes_exact_reply_once_and_closes_stale_claim() {
        use std::io::Read;
        let (b, mut peer) = channel();
        let id = c"0123456789abcdef0123456789abcdef";
        assert!(b.owner_offer(id, c"token", c"prepared"));
        if let Slot::Waiting(ref mut record) = *b.slot.lock().unwrap() {
            record.deadline = Instant::now();
        }
        b.ordinary_expire();
        let expected = b"{\"id\": \"0123456789abcdef0123456789abcdef\", \"stdout\": \"\", \"stderr\": \"Approval expired\", \"exit\": 126, \"truncated\": false}\n";
        let mut got = vec![0; expected.len()];
        peer.read_exact(&mut got).unwrap();
        assert_eq!(&got, expected);
        assert!(b.owner_view(Some(c"token"), None).is_none());
        assert!(!b.owner_finish(id));
        b.ordinary_expire();
        peer.set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        assert!(peer.read(&mut [0]).is_err());
    }

    #[test]
    fn ordinary_runner_exclusively_owns_reader_during_callback_and_close() {
        use std::sync::{mpsc, Arc};
        let (b, mut peer) = channel();
        let b = Arc::new(b);
        let (ready, entered) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let b1 = b.clone();
        let worker = std::thread::spawn(move || {
            b1.ordinary_run(|line| {
                assert_eq!(line, b"first");
                ready.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(2)).unwrap();
                true
            })
        });
        peer.write_all(b"first\nsecond\n").unwrap();
        entered.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!b.ordinary_run(|_| panic!("second reader")));
        let mut out = [0; MAX_REQUEST];
        assert_eq!(
            unsafe { lyra_bridge_read(&b, out.as_mut_ptr(), MAX_REQUEST) },
            -2
        );
        b.owner_close();
        release.send(()).unwrap();
        assert!(worker.join().unwrap());
        assert_eq!(b.owner_state(), OwnerBridgeState::Closed);
    }

    #[test]
    fn idle_tick_keeps_partial_record_and_atomic_expiration_wins_claim() {
        let (b, mut peer) = channel();
        peer.write_all(b"partial").unwrap();
        let mut out = [0u8; MAX_REQUEST];
        let mut read = || unsafe { lyra_bridge_read(&b, out.as_mut_ptr(), MAX_REQUEST) };
        assert_eq!(read(), -1); // partial chunk
        assert_eq!(read(), -1); // real read timeout, no new data
        peer.write_all(b"-record\n").unwrap();
        assert_eq!(read(), 14);
        assert_eq!(&out[..14], b"partial-record");
        let p = CString::new("prepared").unwrap();
        let id = CString::new("id").unwrap();
        let token = CString::new("host-token").unwrap();
        unsafe {
            assert!(lyra_bridge_offer(
                &b,
                id.as_ptr(),
                token.as_ptr(),
                p.as_ptr()
            ));
            if let Slot::Waiting(ref mut record) = *b.slot.lock().unwrap() {
                record.deadline = Instant::now() - Duration::from_secs(1);
            }
            assert!(lyra_bridge_view(&b, token.as_ptr(), ptr::null_mut()).is_null());
            assert_eq!(CString::from_raw(lyra_bridge_expire(&b)), id);
            assert!(lyra_bridge_expire(&b).is_null());
            assert!(!lyra_bridge_finish(&b, id.as_ptr()));
        }
    }
}

include!("bridge_owner.rs");

#[cfg(all(unix, feature = "host-share"))]
#[path = "bridge_intake/mod.rs"]
mod intake;
