//! Even when CI enables every feature, the regular MCP host has no CLI planner.
use std::process::Command;

#[test]
fn normal_host_refuses_development_commands_before_connecting() {
    for flag in ["--repository", "--claude-planner"] {
        let output = Command::new(env!("CARGO_BIN_EXE_ade-stonetread"))
            .env_clear()
            .arg(flag)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("ade-stonetread-dev"));
    }
}
