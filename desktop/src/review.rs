//! A minimal display projection. Never include model environment values in a dialog.
use crate::{Result, desktop_approval::Launch};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub launch: Launch,
    pub edit: bool,
    label: Option<String>,
    commands: usize,
    #[serde(default)]
    extensions: usize,
    #[serde(default)]
    native: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    claude_login: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    claude_settings: bool,
    checks: usize,
}
impl Review {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let data: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| "invalid_connection")?;
        let path = |name: &str| {
            data[name]
                .as_str()
                .map(Path::new)
                .ok_or("invalid_workspace")
        };
        Ok(Self {
            launch: Launch::inspect(path("workspace")?, path("claude_path")?)?,
            edit: data["tools"] == "edit",
            label: data["workspace_label"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.chars().count() <= 80
                        && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c))
                })
                .map(str::to_owned),
            extensions: data["execution"]["extensions"]
                .as_object()
                .map_or(0, |m| m.len()),
            native: data["execution"]["isolated_extensions"] == true,
            commands: data["test_commands"].as_array().map_or(0, Vec::len),
            claude_login: data["claude_login"] == true,
            claude_settings: data["claude_settings"] == true,
            checks: data["checks"]["targets"].as_array().map_or(0, Vec::len),
        })
    }
    pub fn summary(&self, previous: Option<&Self>) -> String {
        let mut changes = Vec::new();
        if let Some(old) = previous {
            if old.launch.tree != self.launch.tree {
                changes.push("작업 폴더")
            }
            if old.launch.executable != self.launch.executable
                || old.launch.program != self.launch.program
            {
                changes.push("실행 파일")
            }
            if old.edit != self.edit {
                changes.push("파일 접근 권한")
            }
            if old.commands != self.commands || old.checks != self.checks {
                changes.push("검사 권한")
            }
            if (old.claude_login, old.claude_settings) != (self.claude_login, self.claude_settings)
            {
                changes.push("Claude Code login 및 사용자 설정")
            }
            if changes.is_empty() {
                changes.push("설정 파일")
            }
        }
        let mut rows = Vec::new();
        if !changes.is_empty() {
            rows.push(format!("변경된 항목  {}", changes.join(", ")))
        }
        let access = if self.edit {
            "편집 허용"
        } else {
            "읽기 전용"
        };
        if let Some(label) = &self.label {
            rows.push(format!("작업 공간  {label}"));
        }
        rows.push(format!("접근 권한  {access}"));
        rows.push(format!(
            "허용된 테스트 명령 {}개 · 독립 검사 {}개",
            self.commands, self.checks
        ));
        if self.claude_login {
            rows.push(
                "Claude Code login 사용 · Claude Code가 계정과 대화 기록을 관리합니다".into(),
            );
        }
        if self.claude_settings {
            rows.push("사용자 설정 연동 · Model, Effort, Permission mode".into());
        }
        if self.extensions > 0 {
            rows.push(format!("등록된 확장 {}개", self.extensions));
        }
        if self.native {
            rows.push("외부 명령, 훅 및 플러그인 실행 가능 · 격리된 환경 전용".into());
        }
        rows.push(format!("작업 폴더  {}", display(&self.launch.workspace)));
        rows.push(format!("실행 파일  {}", display(&self.launch.executable)));
        rows.join("\n")
    }
}

pub fn display(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { '�' } else { c })
        .take(100)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn show_access_changes_without_exposing_authentication_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let mut data = json!({"workspace":tmp.path(),"claude_path":std::env::current_exe().unwrap(),"model_env_file":"secret-canary"});
        let before = Review::parse(data.to_string().as_bytes()).unwrap();
        assert!(before.summary(None).contains("읽기 전용"));
        data["tools"] = json!("edit");
        data["test_commands"] = json!(["ade-test-unit"]);
        data["checks"] = json!({"targets":["build","check"]});
        let after = Review::parse(data.to_string().as_bytes()).unwrap();
        let detail = after.summary(Some(&before));
        assert!(detail.contains("파일 접근 권한") && detail.contains("검사 권한"));
        assert!(detail.contains("편집 허용") && detail.contains("테스트 명령 1개 · 독립 검사 2개"));
        assert!(!detail.contains("secret-canary"));
        assert!(!detail.contains(tmp.path().parent().unwrap().to_str().unwrap()));
        assert!(
            !serde_json::to_string(&after)
                .unwrap()
                .contains("secret-canary")
        );
    }
}
