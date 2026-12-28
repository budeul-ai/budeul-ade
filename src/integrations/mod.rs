//! The coding agent is chosen by the operator. Only Claude Code is supported.
//! The runner consumes ProcessIo and never sees the provider wire format.
pub mod claude;
pub(crate) use claude::{catalog::Cache as ModelCatalog, spawn_cli as launch};

pub fn capabilities() -> serde_json::Value {
    serde_json::json!({"id":claude::ID,"resume":true,"cancel":true})
}
