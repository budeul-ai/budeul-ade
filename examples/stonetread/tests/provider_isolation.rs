//! Even when CI enables every feature, the regular MCP host has no CLI planner.
use std::process::Command;

#[test]
fn normal_host_refuses_development_commands_before_connecting() {
    for args in [
        &["--repository"][..],
        &["--claude-planner"],
        &["--status", "--repository"],
        &["--status", "--claude-planner"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ade-stonetread"))
            .env_clear()
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "args: {args:?}");
        assert!(output.stdout.is_empty(), "args: {args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("ade-stonetread-dev"),
            "args: {args:?}"
        );
    }
}
