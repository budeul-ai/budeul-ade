//! Keep connection files, launch tickets and credentials native. The session
//! picker displays reviewed workspace folders separately from this transport.
use crate::{Result, profile::Profile, registry::Identity};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    time::Duration,
};

const OFFLINE: &str = "offline";
const INVALID: &str = "invalid_connection";
const CAP: u64 = 64 * 1024 * 1024;

pub enum Connection {
    Attached {
        client: Client,
        origin: String,
        ticket: String,
    },
    Child(Local),
}

pub struct Local {
    child: Child,
    reader: BufReader<ChildStdout>,
    endpoint: String,
}

impl Drop for Local {
    fn drop(&mut self) {
        // The daemon exits on EOF. A running supervisor owns an independent process group.
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

fn address(value: &str) -> Result<String> {
    let addr: SocketAddrV4 = value
        .strip_prefix("http://")
        .ok_or(INVALID)?
        .parse()
        .map_err(|_| INVALID)?;
    if addr.ip() != &Ipv4Addr::LOCALHOST || addr.port() == 0 {
        return Err(INVALID);
    }
    Ok(format!("http://{addr}"))
}

fn parse_launcher(bytes: &[u8]) -> Result<(String, String)> {
    // This is data, not a file to execute or navigate to.
    let input = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    const HEADER: &str = concat!(
        r#"<!doctype html><meta charset="utf-8"><meta name="referrer" content="no-referrer">"#,
        "\n<title>Open budeul ADE</title>"
    );
    let link = input
        .strip_prefix(HEADER)
        .unwrap_or(input)
        .strip_prefix("<script>location.replace(\"")
        .ok_or(INVALID)?;
    let (host, ticket) = link.split_once("/#").ok_or(INVALID)?;
    let ticket = ticket
        .trim_end()
        .strip_suffix("\")</script>")
        .ok_or(INVALID)?;
    if ticket.len() != 64 || !ticket.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    let origin = address(host)?;
    if origin != host {
        return Err(INVALID);
    }
    Ok((origin, ticket.into()))
}

/// Validate the entire launcher before showing a changed-port prompt.
pub fn console_port(profile: &Profile) -> Result<u16> {
    let (origin, _) = parse_launcher(&profile.verified_bytes()?)?;
    Ok(origin
        .strip_prefix("http://")
        .ok_or(INVALID)?
        .parse::<SocketAddrV4>()
        .map_err(|_| INVALID)?
        .port())
}

fn line(reader: &mut impl BufRead, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .take(max + 1)
        .read_until(b'\n', &mut data)
        .map_err(|_| OFFLINE)?;
    if data.len() as u64 > max || data.pop() != Some(b'\n') {
        return Err(OFFLINE);
    }
    Ok(data)
}

impl Connection {
    #[cfg(test)]
    pub fn stop_test_child(&mut self) {
        let Self::Child(local) = self else {
            panic!("expected a local test daemon")
        };
        local.child.kill().unwrap();
        local.child.wait().unwrap();
    }

    // Only a positively reaped child may be restarted. Transport errors alone
    // do not justify starting another listener against the same state.
    pub fn child_exited(&mut self) -> Result<bool> {
        match self {
            Self::Child(local) => local
                .child
                .try_wait()
                .map(|s| s.is_some())
                .map_err(|_| OFFLINE),
            Self::Attached { .. } => Ok(false),
        }
    }

    pub fn attach(profile: &Profile) -> Result<Self> {
        let (origin, ticket) = parse_launcher(&profile.verified_bytes()?)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| OFFLINE)?;
        Ok(Self::Attached {
            client,
            origin,
            ticket,
        })
    }

    pub fn start(program: &Path, profile: &Profile) -> Result<Self> {
        profile.verify()?;
        let approval = profile.approval()?;
        if !program.is_file() {
            return Err("daemon_missing");
        }
        let mut child = Command::new(program)
            .arg("serve")
            .arg("--config")
            .arg(&profile.path)
            .arg("--desktop-pipe")
            .arg("--approved-profile")
            .arg(approval)
            .current_dir("/")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "daemon_unavailable")?;
        let reader = BufReader::new(child.stdout.take().ok_or(OFFLINE)?);
        let mut local = Local {
            child,
            reader,
            endpoint: String::new(),
        };
        let Ok(hello) = line(&mut local.reader, 256) else {
            let mut error = String::new();
            if let Some(stderr) = local.child.stderr.take() {
                let _ = stderr.take(512).read_to_string(&mut error);
            }
            return Err(match error.trim().strip_prefix("budeul-ade: ") {
                Some("listener_already_running") => "listener_already_running",
                Some("lease_invalid_or_expired") => "lease_changed",
                Some("profile_changed" | "launcher_changed") => "profile_changed",
                Some("workspace_replaced") => "workspace_replaced",
                Some("configured_file_missing") => "configured_file_missing",
                Some("untrusted_launcher_path" | "unsafe_launcher_permissions") => {
                    "untrusted_launcher_path"
                }
                Some("listen_failed") => "listen_failed",
                _ => "daemon_unavailable",
            });
        };
        let origin = std::str::from_utf8(&hello)
            .ok()
            .and_then(|s| s.strip_prefix("listening on "))
            .and_then(|s| s.strip_suffix("/mcp"))
            .ok_or(INVALID)?;
        local.endpoint = format!("{}/mcp", address(origin)?);
        Ok(Self::Child(local))
    }

    pub fn endpoint(&self) -> Option<&str> {
        match self {
            Self::Child(local) => Some(&local.endpoint),
            Self::Attached { .. } => None,
        }
    }

    pub fn identity(&mut self) -> Result<Option<Identity>> {
        let value = self.request("identity", json!({}))?;
        // v0.1.1 can still be attached, but cannot safely restore a previous pin.
        if value["error"] == "unknown_tool" {
            return Ok(None);
        }
        if value.get("error").is_some() {
            return Err("lease_changed");
        }
        let identity: Identity = serde_json::from_value(value).map_err(|_| INVALID)?;
        identity.validate()?;
        Ok(Some(identity))
    }

    pub fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        if !matches!(
            name,
            "state"
                | "approval_list"
                | "approval_read"
                | "workspace_settings"
                | "workspace_capabilities"
                | "session_settings"
                | "approval_respond"
                | "session_resume"
                | "session_open"
                | "session_close"
                | "turn_start"
                | "turn_read"
                | "turn_cancel"
                | "turn_followup"
                | "withdraw"
        ) {
            return Err("unknown_tool");
        }
        self.request(name, args)
    }

    fn request(&mut self, name: &str, args: Value) -> Result<Value> {
        if !args.is_object() {
            return Err("invalid_arguments");
        }
        let mut body =
            serde_json::to_vec(&json!({"name":name,"arguments":args})).map_err(|_| INVALID)?;
        if body.len() >= 512 * 1024 {
            return Err("invalid_arguments");
        }
        let bytes = match self {
            Self::Child(local) => {
                body.push(b'\n');
                let pipe = local.child.stdin.as_mut().ok_or(OFFLINE)?;
                pipe.write_all(&body)
                    .and_then(|()| pipe.flush())
                    .map_err(|_| OFFLINE)?;
                line(&mut local.reader, CAP)?
            }
            Self::Attached {
                client,
                origin,
                ticket,
            } => {
                let response = client
                    .post(format!("{origin}/api"))
                    .header("origin", origin.as_str())
                    .header("x-ade-console", ticket.as_str())
                    .header("content-type", "application/json")
                    .body(body)
                    .send()
                    .map_err(|_| OFFLINE)?;
                match response.status().as_u16() {
                    204 => return Ok(Value::Null),
                    401 | 403 => return Err("lease_changed"),
                    200 | 400 => (),
                    _ => return Err(OFFLINE),
                }
                let mut bytes = Vec::new();
                response
                    .take(CAP + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| OFFLINE)?;
                if bytes.len() as u64 > CAP {
                    return Err(OFFLINE);
                }
                bytes
            }
        };
        let response: Value = serde_json::from_slice(&bytes).map_err(|_| OFFLINE)?;
        match response["error"].as_str() {
            Some("lease_changed" | "lease_invalid_or_expired" | "cannot_open_private_file") => {
                Err("lease_changed")
            }
            Some("workspace_replaced") => Err("workspace_replaced"),
            _ => Ok(response),
        }
    }
}

pub fn bundled_program() -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe().map_err(|_| "daemon_missing")?;
    let path = exe.with_file_name("budeul-ade");
    let metadata = fs::symlink_metadata(&path).map_err(|_| "daemon_missing")?;
    if !metadata.is_file() {
        return Err("daemon_missing");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_loopback_launchers() {
        let valid = format!(
            "<script>location.replace(\"http://127.0.0.1:12345/#{}\")</script>",
            "a".repeat(64)
        );
        assert!(parse_launcher(valid.as_bytes()).is_ok());
        assert!(parse_launcher(format!("arbitrary prefix{valid}").as_bytes()).is_err());
        assert!(parse_launcher(valid.replace("12345", "0").as_bytes()).is_err());
        assert!(parse_launcher(valid.replace("12345", "012345").as_bytes()).is_err());
        for address in [
            "localhost",
            "127.0.0.2",
            "127.0.0.1@other.test",
            "0.0.0.0",
            "127.0.0.1/path",
        ] {
            assert!(parse_launcher(valid.replace("127.0.0.1", address).as_bytes()).is_err());
        }
        assert!(parse_launcher(valid.replace("/#", "/?ticket=").as_bytes()).is_err());
    }
}

#[cfg(test)]
mod integration {
    use super::*;

    #[test]
    #[ignore = "run scripts/check-desktop.sh with an isolated offline workspace"]
    fn sidecar_resume_replay_and_close() {
        let bin = std::env::var_os("ADE_TEST_BINARY").unwrap();
        let config = std::path::PathBuf::from(std::env::var_os("ADE_TEST_CONFIG").unwrap());
        let dir = config.parent().unwrap();
        let profile = Profile::new(config.clone(), false).unwrap();
        profile.verify().unwrap();
        let start = || Connection::start(Path::new(&bin), &profile).unwrap();
        let mut sidecar = start();
        let scope = sidecar.identity().unwrap().unwrap();
        assert!(sidecar.call("identity", json!({})).is_err());
        let sid = sidecar
            .call("session_open", json!({"request_id":"s"}))
            .unwrap()["session_id"]
            .clone();
        for (key, prompt, want) in [("one", "apple", "apple"), ("two", "pear", "apple -> pear")] {
            let args = json!({"session_id":sid,"request_id":key,"prompt":prompt});
            let first = sidecar.call("turn_start", args.clone()).unwrap();
            assert_eq!(
                first["turn_id"],
                sidecar.call("turn_start", args).unwrap()["turn_id"]
            );
            for _ in 0..150 {
                let data = sidecar.call("state", json!({})).unwrap();
                if data["sessions"][0]["turns"][0]["status"] == "succeeded" {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let data = sidecar.call("state", json!({})).unwrap();
            assert_eq!(data["sessions"][0]["turns"][0]["output"]["answer"], want);
            drop(sidecar);
            sidecar = start();
        }
        assert_eq!(
            fs::read_to_string(dir.join("work/launches"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert_eq!(
            sidecar
                .call("session_close", json!({"session_id":sid}))
                .unwrap()["status"],
            "closed"
        );
        let old = sidecar
            .call("session_open", json!({"request_id":"pinned"}))
            .unwrap()["session_id"]
            .clone();
        for i in 0..50 {
            sidecar
                .call("session_open", json!({"request_id":format!("extra-{i}")}))
                .unwrap();
        }
        drop(sidecar);
        let mut sidecar = start();
        assert!(sidecar.identity().unwrap().unwrap() == scope);
        let default = sidecar.call("state", json!({})).unwrap();
        let visible = default["sessions"].as_array().unwrap();
        assert_eq!(visible.len(), 50);
        assert!(!visible.iter().any(|s| s["id"] == old));
        let first = sidecar
            .call("state", json!({"revision":null,"session_id":old}))
            .unwrap();
        assert_eq!(first["sessions"][0]["id"], old);
        assert!(sidecar.call("run_shell", json!({})).is_err());
        fs::write(&config, b"{}").unwrap();
        assert!(matches!(profile.verify(), Err("profile_changed")));
    }
}
