//! Native operator choices. Persist paths and fingerprints only, never model credentials.
use crate::{
    Result,
    desktop_approval::Launch,
    dialogs::Dialogs,
    registry::Registry,
    review::{Review, display},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const IO: &str = "profile_unavailable";
const PRIVATE: &str = "private_file_required";
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub path: PathBuf,
    pub fingerprint: String,
    pub attached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
}

/// A native selection belongs to the current view. The webview only sends its
/// opaque key back and cannot substitute a path in a session request.
pub struct SessionFolder {
    pub key: String,
    pub setup: Option<FolderSetup>,
    path: PathBuf,
    identity: (u64, u64),
}

impl SessionFolder {
    pub fn pick(dir: &Path, selected: &Path) -> Result<Self> {
        let path = project_path(dir, selected)?;
        let meta = fs::metadata(&path).map_err(|_| "invalid_workspace")?;
        Ok(Self {
            key: Uuid::new_v4().to_string(),
            setup: None,
            path,
            identity: (meta.dev(), meta.ino()),
        })
    }

    pub fn path(&self) -> Result<&Path> {
        let meta = fs::symlink_metadata(&self.path).map_err(|_| "workspace_replaced")?;
        if !meta.is_dir() || (meta.dev(), meta.ino()) != self.identity {
            return Err("workspace_replaced");
        }
        Ok(&self.path)
    }
}

pub fn private_file(path: &Path) -> Result<Vec<u8>> {
    read_private(path, 32768)
}

pub(super) fn read_private(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| IO)?;
    let m = f.metadata().map_err(|_| IO)?;
    if !path.is_absolute()
        || !m.is_file()
        || m.nlink() != 1
        || m.uid() != rustix::process::geteuid().as_raw()
        || m.mode() & 0o077 != 0
    {
        return Err(PRIVATE);
    }
    let mut data = Vec::new();
    f.take(limit + 1).read_to_end(&mut data).map_err(|_| IO)?;
    if data.len() as u64 > limit {
        return Err(PRIVATE);
    }
    Ok(data)
}
pub(super) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| IO)?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|_| IO)
}
pub(super) fn hash(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes.as_ref()))
}
impl Profile {
    /// The operator can inspect the working directory, never the path of the
    /// private configuration, launcher, credentials or external connection file.
    pub fn folder(&self) -> Option<&Path> {
        if self.attached {
            return None;
        }
        self.review.as_ref().map(|r| r.launch.workspace.as_path())
    }
    pub fn new(path: PathBuf, attached: bool) -> Result<Self> {
        let bytes = private_file(&path)?;
        Ok(Self {
            path,
            attached,
            fingerprint: hash(&bytes),
            review: if attached {
                None
            } else {
                Some(Review::parse(&bytes)?)
            },
        })
    }
    /// Only the original private folder layout and an unchanged, reviewed
    /// launch can be reopened by an idle poll. An attached console or a
    /// manually selected operator config must go through explicit reconnect.
    pub fn owned_by(&self, dir: &Path) -> bool {
        if self.attached {
            return false;
        }
        let Ok(bytes) = self.verified_bytes() else {
            return false;
        };
        let Ok(data) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return false;
        };
        let Some(id) = data["workspace_id"].as_str() else {
            return false;
        };
        let root = dir.join("assignments").join(id);
        Uuid::parse_str(id).is_ok()
            && data["access"] == "local"
            && self.path == root.join("config.json")
            && root.canonicalize().is_ok_and(|path| path == root)
            && data["state_dir"] == json!(root.join("data"))
            && data["runner_home"] == json!(root.join("homes"))
    }

    pub fn local_tree(&self) -> Option<&str> {
        self.review.as_ref().map(|r| r.launch.tree.as_str())
    }
    pub fn approval(&self) -> Result<String> {
        self.review
            .as_ref()
            .ok_or("profile_changed")?
            .launch
            .approval(&self.fingerprint)
    }
    pub fn verified_bytes(&self) -> Result<Vec<u8>> {
        let bytes = private_file(&self.path)?;
        if self.fingerprint != hash(&bytes) {
            return Err("profile_changed");
        }
        if !self.attached && self.review.as_ref() != Some(&Review::parse(&bytes)?) {
            return Err("launcher_changed");
        }
        Ok(bytes)
    }
    pub fn verify(&self) -> Result<()> {
        self.verified_bytes().map(drop)
    }
}

pub fn ensure_dir(dir: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|_| IO)?;
    let meta = fs::symlink_metadata(dir).map_err(|_| IO)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
    {
        return Err(IO);
    }
    Ok(())
}

pub fn choose(
    dialogs: &Dialogs,
    kind: &str,
    key: Option<&str>,
    dir: &Path,
    registry: &Registry,
) -> Result<Profile> {
    let (path, attached) = match kind {
        "resume" | "recent" => {
            let entry = registry.get(if kind == "resume" {
                None
            } else {
                Some(key.ok_or("no_connection")?)
            })?;
            (entry.profile.path.clone(), entry.profile.attached)
        }
        "folder" => return new_project(dialogs, dir, registry, &dialogs.folder()?, None),
        "attach" => (
            dialogs.file("실행 중인 ADE의 open.html 선택", Some("html"))?,
            true,
        ),
        "local" => (
            dialogs.file("신뢰하는 ADE 설정 파일 선택", Some("json"))?,
            false,
        ),
        _ => return Err("invalid_selection"),
    };
    confirm_file(
        dialogs,
        path,
        attached,
        registry,
        kind == "resume" || kind == "recent",
    )
}

fn confirm_file(
    dialogs: &Dialogs,
    path: PathBuf,
    attached: bool,
    registry: &Registry,
    from_list: bool,
) -> Result<Profile> {
    let previous = registry.by_path(&path);
    let next = Profile::new(path, attached)?;
    if previous == Some(&next) {
        return Ok(next);
    }
    if attached {
        let port = crate::connection::console_port(&next)?;
        if from_list || previous.is_some() {
            dialogs.confirm(
                "외부 ADE 연결이 변경되었습니다",
                format!("연결 파일  {}\n새 로컬 포트  {port}\n접속 정보를 다시 검증합니다. 이전 지시는 재전송하지 않습니다.",display(&next.path)),
                "확인 후 다시 연결",
            )?;
            next.verify()?;
        }
    } else {
        let review = next.review.as_ref().ok_or(IO)?;
        let detail = review.summary(previous.and_then(|p| p.review.as_ref()));
        dialogs.confirm(
            "이 설정으로 ADE를 실행할까요?",
            format!(
                "{detail}\n설정  {} · {}",
                display(&next.path),
                &next.fingerprint[..10]
            ),
            if review.edit {
                "편집 허용 후 열기"
            } else {
                "읽기 전용으로 열기"
            },
        )?;
        next.verify()?;
    }
    Ok(next)
}

// Only inspect configurations made by the folder picker, and only after the
// operator chooses that folder. Removing a bookmark must not fork its history.
fn existing_project(dir: &Path, workspace: &Path) -> Result<Option<PathBuf>> {
    let assignments = dir.join("assignments");
    if !assignments.try_exists().map_err(|_| IO)? {
        return Ok(None);
    }
    ensure_dir(&assignments)?;
    let mut found = None;
    for entry in fs::read_dir(assignments).map_err(|_| IO)? {
        let entry = entry.map_err(|_| IO)?;
        if !entry.file_type().map_err(|_| IO)?.is_dir()
            || Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err()
        {
            continue;
        }
        let path = entry.path().join("config.json");
        if !path.try_exists().map_err(|_| IO)? {
            continue;
        }
        let config: serde_json::Value =
            serde_json::from_slice(&private_file(&path)?).map_err(|_| IO)?;
        if config["workspace"].as_str().map(Path::new) == Some(workspace)
            && found.replace(path).is_some()
        {
            return Err("multiple_assignments");
        }
    }
    Ok(found)
}

fn project_path(dir: &Path, selected: &Path) -> Result<PathBuf> {
    let workspace = selected.canonicalize().map_err(|_| IO)?;
    if workspace.to_str().is_none()
        || !workspace.is_dir()
        || workspace.parent().is_none()
        || dir.starts_with(&workspace)
        || workspace.starts_with(dir)
    {
        return Err("invalid_workspace");
    }
    Ok(workspace)
}

pub fn folder_preview(
    dir: &Path,
    folder: &SessionFolder,
    registry: &Registry,
) -> Result<serde_json::Value> {
    let path = folder.path()?;
    let new = registry.for_folder(path)?.is_none() && existing_project(dir, path)?.is_none();
    Ok(json!({"key":folder.key,"name":display(path),"folder":path,"newFolder":new}))
}

/// This selection stays in native memory until the view consumes or discards it.
/// A preview uses a disposable profile. It grants no access to the working tree.
pub struct FolderSetup {
    launcher: PathBuf,
    launch: Launch,
    model: Option<PathBuf>,
    sync_preferences: bool,
}

impl FolderSetup {
    pub fn choose(dialogs: &Dialogs, workspace: &Path) -> Result<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or(IO)?;
        let known = [
            home.join(".local/bin/claude"),
            PathBuf::from("/usr/local/bin/claude"),
            PathBuf::from("/opt/homebrew/bin/claude"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let launcher = match known {
            Some(path) => path,
            None => dialogs.file("Claude Code 실행 파일 선택", None)?,
        };
        let launch = Launch::inspect(workspace, &launcher)?;
        let signed_in=dialogs.login(format!("실행 파일  {}\n신뢰하는 Claude Code에서 Model, Effort, Permission mode를 가져옵니다. 로그인 사용 시 Claude Code가 계정과 대화 기록을 관리합니다. 사용자 Hooks, Plugins, MCP 서버는 가져오지 않습니다.",launch.executable.display()))?;
        let model = if signed_in {
            None
        } else {
            let path = dialogs.file(
                "Choose a private model environment JSON file (0600)",
                Some("json"),
            )?;
            private_file(&path)?;
            if path.canonicalize().map_err(|_| IO)?.starts_with(workspace) {
                return Err("invalid_workspace");
            }
            Some(path)
        };
        Ok(Self {
            launcher,
            launch,
            model,
            sync_preferences: true,
        })
    }

    fn config(
        &self,
        stage: &Path,
        root: &Path,
        id: &str,
        workspace: &Path,
        tools: &str,
    ) -> Result<Profile> {
        if self.launch != Launch::inspect(workspace, &self.launcher)? {
            return Err("launcher_changed");
        }
        for name in ["data", "homes"] {
            ensure_dir(&stage.join(name))?;
        }
        let path = stage.join("config.json");
        let label = workspace.file_name().and_then(|s| s.to_str()).filter(|s| {
            s.chars().count() <= 80
                && s.chars()
                    .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
        });
        let data = json!({"workspace_id":id,"generation":1,"workspace":workspace,"workspace_label":label,
            "access":"local","state_dir":root.join("data"),"runner_home":root.join("homes"),
            "listen":"127.0.0.1:0","claude_path":self.launcher,"model_env_file":self.model,
            "model_discovery":true,"claude_login":self.model.is_none(),"claude_settings":self.sync_preferences,
            "tools":tools,"allow_followups":true,
            "execution":{"profiles":{"review":{"permission_mode":"plan","effort":"high"},
                "explore":{"read_only":true,"permission_mode":"plan","effort":"low"}}}});
        write(&path, data.to_string().as_bytes())?;
        let profile = Profile::new(path, false)?;
        if profile
            .review
            .as_ref()
            .is_none_or(|r| r.launch != self.launch)
        {
            return Err("launcher_changed");
        }
        Ok(profile)
    }

    pub fn preview(
        &self,
        program: &Path,
        dir: &Path,
        workspace: &Path,
    ) -> Result<serde_json::Value> {
        let temp = tempfile::tempdir_in(dir).map_err(|_| IO)?;
        let profile = self.config(temp.path(), temp.path(), "preview", workspace, "read")?;
        let result = std::process::Command::new(program)
            .arg("models")
            .arg("--config")
            .arg(&profile.path)
            .arg("--approved-profile")
            .arg(profile.approval()?)
            .current_dir("/")
            .env_clear()
            .output()
            .map_err(|_| IO)?;
        if !result.status.success() || result.stdout.len() > 262144 {
            return Err("catalog_unavailable");
        }
        profile.verify()?;
        serde_json::from_slice(&result.stdout).map_err(|_| "catalog_unavailable")
    }
}

pub fn new_project(
    dialogs: &Dialogs,
    dir: &Path,
    registry: &Registry,
    selected: &Path,
    setup: Option<&FolderSetup>,
) -> Result<Profile> {
    let workspace = project_path(dir, selected)?;
    if let Some(profile) = registry.for_folder(&workspace)? {
        return confirm_file(
            dialogs,
            profile.path.clone(),
            profile.attached,
            registry,
            true,
        );
    }
    if let Some(path) = existing_project(dir, &workspace)? {
        return confirm_file(dialogs, path, false, registry, false);
    }
    let prepared;
    let setup = match setup {
        Some(s) => s,
        None => {
            prepared = FolderSetup::choose(dialogs, &workspace)?;
            &prepared
        }
    };
    let tools=dialogs.access(format!("작업 폴더  {}\n실행 파일  {}\n인증  {}\n편집을 허용하면 파일이 바뀔 수 있습니다. Bash는 허용하지 않습니다.",
        display(&workspace),display(&setup.launch.executable),if setup.model.is_none(){"Claude Code login"}else{"Model environment JSON"}))?;
    let id = Uuid::new_v4().to_string();
    let parent = dir.join("assignments");
    ensure_dir(&parent)?;
    // Publish the config only after the complete launch was checked again.
    let stage = tempfile::tempdir_in(&parent).map_err(|_| IO)?;
    let root = parent.join(&id);
    let checked = setup.config(stage.path(), &root, &id, &workspace, tools)?;
    fs::rename(stage.path(), &root).map_err(|_| IO)?;
    let profile = Profile {
        path: root.join("config.json"),
        ..checked
    };
    profile.verify()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_a_folder_is_read_only_and_rejects_replacements() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().canonicalize().unwrap();
        let dir = parent.join("settings");
        let repo = parent.join("project");
        ensure_dir(&dir).unwrap();
        fs::create_dir(&repo).unwrap();
        let selected = SessionFolder::pick(&dir, &repo).unwrap();
        let registry = Registry::load(&dir).unwrap();
        let preview = folder_preview(&dir, &selected, &registry).unwrap();
        assert_eq!(preview["folder"], json!(repo));
        assert_eq!(preview["newFolder"], true);
        assert!(preview.get("models").is_none());
        assert!(!dir.join("assignments").exists());
        assert!(SessionFolder::pick(&dir, &dir).is_err());
        assert!(SessionFolder::pick(&dir, &parent).is_err());
        fs::rename(&repo, parent.join("moved")).unwrap();
        fs::create_dir(&repo).unwrap();
        assert_eq!(selected.path(), Err("workspace_replaced"));
    }

    #[test]
    #[ignore = "requires the offline daemon binary"]
    fn trusted_preview_is_disposable_and_rejects_a_replaced_launcher() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let project = path.join("project");
        let storage = path.join("profiles");
        ensure_dir(&project).unwrap();
        ensure_dir(&storage).unwrap();
        let launcher = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fixtures/claude.py");
        let model = path.join("secret.json");
        write(
            &model,
            br#"{"CLAUDE_CODE_OAUTH_TOKEN":"CANARY_offline_subscription_fixture"}"#,
        )
        .unwrap();
        let mut setup = FolderSetup {
            launch: Launch::inspect(&project, &launcher).unwrap(),
            launcher,
            model: Some(model),
            sync_preferences: false,
        };
        let program = PathBuf::from(std::env::var_os("ADE_TEST_BINARY").unwrap());
        let info = setup.preview(&program, &storage, &project).unwrap();
        assert!(
            info["models"]
                .as_array()
                .unwrap()
                .contains(&json!("claude-fable-5-2[1m]"))
        );
        assert!(!info.to_string().contains("CANARY"));
        assert!(fs::read_dir(&storage).unwrap().next().is_none());
        assert!(fs::read_dir(&project).unwrap().next().is_none());
        setup.launch.program = "old".to_owned();
        assert_eq!(
            setup.preview(&program, &storage, &project),
            Err("launcher_changed")
        );
    }

    #[test]
    fn removed_folder_bookmarks_require_approval_instead_of_a_second_assignment() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("demo");
        assert!(existing_project(dir.path(), &work).unwrap().is_none());
        let make = || {
            let root = dir
                .path()
                .join("assignments")
                .join(Uuid::new_v4().to_string());
            ensure_dir(&root).unwrap();
            let p = root.join("config.json");
            write(&p, json!({"workspace":work}).to_string().as_bytes()).unwrap();
            p
        };
        let path = make();
        assert_eq!(existing_project(dir.path(), &work).unwrap(), Some(path));
        make();
        assert_eq!(
            existing_project(dir.path(), &work),
            Err("multiple_assignments")
        );
    }
}
