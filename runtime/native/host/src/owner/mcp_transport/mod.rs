//! Isolated direct MCP stdio prerequisite. Not linked until owner handoff.
//! No real executable/permission/guest integration and no HTTPS fallback.
#![allow(dead_code)]
mod exact_json;
mod plan;
mod protocol;
mod stdio;
#[cfg(test)]
mod tests;
