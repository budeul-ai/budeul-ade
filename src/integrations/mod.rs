//! The coding agent is chosen by the operator. Only Claude Code is supported.
//! The runner consumes ProcessIo and never sees the provider wire format.
pub mod claude;
pub(crate) use claude::spawn_cli as launch;
