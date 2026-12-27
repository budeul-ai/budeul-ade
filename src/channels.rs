//! Deliberate intersection of desktop and private HTTP controls. The desktop
//! has a separate identity handshake and never accepts arbitrary MCP names.
pub const OPERATOR: &[&str] = &[
    "state",
    "withdraw",
    "session_open",
    "session_close",
    "session_settings",
    "session_resume",
    "workspace_capabilities",
    "workspace_settings",
    "turn_start",
    "turn_read",
    "turn_cancel",
    "turn_followup",
    "approval_list",
    "approval_read",
    "approval_respond",
];

pub fn operator(name: &str) -> bool {
    OPERATOR.contains(&name)
}
