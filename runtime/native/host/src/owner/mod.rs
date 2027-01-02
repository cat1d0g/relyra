//! Single supervised Rust owner.
pub(crate) mod approved_proxy;
pub(crate) mod clean_catalog;
pub(crate) mod build_plan;
mod clean_trees;
pub(crate) mod clean_mcp;
pub(crate) mod clean_dispatch;
pub(crate) mod shell_proposal;
pub(crate) mod ordinary_registration;
pub(crate) mod ordinary_stopped;
pub(crate) mod vm_pool;
pub(crate) mod vm_store;

#[cfg(test)]
mod vm_pool_tests;

pub(crate) mod fixture;

pub(crate) mod live_bridge;

pub(crate) mod management_view;
pub(crate) mod mount_plan;

pub(crate) mod dynamic_mount;

pub(crate) mod management_diagnostics;
mod environment_report;

pub(crate) mod paseo_observation;
pub(crate) mod paseo_host;

#[cfg(all(test, unix))]
pub(crate) mod dispatch_status;

pub(crate) mod workspace;

pub(crate) mod local;
pub(crate) mod lyra_filter;
mod guest_mac;
pub(crate) mod local_scope;
pub(crate) mod runtime_owner;

// Pure submit-only VM proposal domain; no production transport/route yet.
#[cfg(unix)]
#[allow(dead_code)]
mod vm_shell_proposal;
