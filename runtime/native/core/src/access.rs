//! Common file broker contract. No grant changes OS policy or retries an I/O.
use std::{fs::File, io};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Read,
    Write,
}
pub enum Admission {
    Opened(File),
    NeedsApproval,
    DeniedByOs(i32),
    Unsupported,
}
pub trait Broker {
    /// Implementations must verify the physical object and return a handle,
    /// never a pathname for a later unguarded reopen.
    fn admit(&self, intent: Intent) -> io::Result<Admission>;
}
#[cfg(windows)]
pub struct WindowsIsolation;
#[cfg(windows)]
impl Broker for WindowsIsolation {
    fn admit(&self, _: Intent) -> io::Result<Admission> {
        Ok(Admission::Unsupported)
    }
}
