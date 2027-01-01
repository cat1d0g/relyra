use super::*;
use std::{
    io::{ErrorKind, Read},
    os::unix::net::UnixStream,
    time::Duration,
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}
#[test]
fn exact_utf8_and_controls_no_truncation_or_overflow() {
    let (a, mut b) = UnixStream::pair().unwrap();
    let console = ConsoleSession::from_stream(a).unwrap();
    b.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let data = "𐀀".repeat(2045) + "\0\r\x1b";
    assert_eq!(
        console.send_owner_bounded(&data, deadline()),
        InputWriteOutcome::Sent
    );
    let mut bytes = vec![0; data.len()];
    b.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, data.as_bytes());
    assert_eq!(
        console.send_owner_bounded("", deadline()),
        InputWriteOutcome::Sent
    );
    assert_eq!(
        console.send_owner_bounded(&(data + "x"), deadline()),
        InputWriteOutcome::NotStarted(InputNotStarted::Invalid)
    );
    assert!(matches!(
        b.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock
    ));
}

#[test]
fn waiting_for_writer_has_same_absolute_deadline() {
    let (a, mut b) = UnixStream::pair().unwrap();
    let console = ConsoleSession::from_stream(a).unwrap();
    b.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let slot = console.writer.lock().unwrap();
    let start = Instant::now();
    assert_eq!(
        console.send_owner_bounded("not sent", start + Duration::from_millis(40)),
        InputWriteOutcome::NotStarted(InputNotStarted::TimedOut)
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(matches!(
        b.read(&mut [0]).unwrap_err().kind(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock
    ));
    drop(slot);
    assert_eq!(
        console.send_owner_bounded("sent", deadline()),
        InputWriteOutcome::Sent
    );
    let mut bytes = [0; 4];
    b.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"sent");
    assert_eq!(
        console.send_owner_bounded("", Instant::now()),
        InputWriteOutcome::NotStarted(InputNotStarted::TimedOut)
    );
    console.close();
    assert_eq!(
        console.send_owner_bounded("closed", deadline()),
        InputWriteOutcome::NotStarted(InputNotStarted::Closed)
    );
}
