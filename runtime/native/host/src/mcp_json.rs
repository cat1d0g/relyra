//! Reuse the exact bounded MCP codec from the native core.
pub(crate) use lyra_runtime_core::mcp_json::{Json, MAX_WIRE};
impl From<lyra_runtime_core::mcp_json::JsonError> for crate::error::Error {
    fn from(error: lyra_runtime_core::mcp_json::JsonError) -> Self {
        Self::Project(error.0)
    }
}
