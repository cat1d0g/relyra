//! Durable journal identity and size bound used by state-file admission.
//! The clean owner does not run the old dispatch journal state machine.
pub(crate) const PATH: &str = "dispatcher/jobs.json";
pub(crate) const MAX_BYTES: usize = 192 * 1024;
