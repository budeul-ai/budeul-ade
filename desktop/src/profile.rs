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
    time::{SystemTime, UNIX_EPOCH},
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
        "folder" => return new_project(dialogs, dir, registry),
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

fn new_project(dialogs: &Dialogs, dir: &Path, registry: &Registry) -> Result<Profile> {
    let workspace = dialogs.folder()?.canonicalize().map_err(|_| IO)?;
    if workspace.parent().is_none() || dir.starts_with(&workspace) || workspace.starts_with(dir) {
        return Err("invalid_workspace");
    }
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
    let model = dialogs.file("운영자 전용 모델 환경 JSON 선택 (0600)", Some("json"))?;
    private_file(&model)?;
    if model
        .canonicalize()
        .map_err(|_| IO)?
        .starts_with(&workspace)
    {
        return Err("invalid_workspace");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or(IO)?;
    let known = [
        home.join(".local/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    let launcher = match known {
        Some(p) => p,
        None => dialogs.file("Claude Code 실행 파일 선택", None)?,
    };
    let launch = Launch::inspect(&workspace, &launcher)?;
    let tools=dialogs.access(format!("작업 폴더  {}\n실행 파일  {}\n\n편집을 허용하면 파일이 바뀔 수 있습니다. Bash는 허용하지 않습니다.",display(&workspace),display(&launch.executable)))?;
    if launch != Launch::inspect(&workspace, &launcher)? {
        return Err("launcher_changed");
    }
    let id = Uuid::new_v4().to_string();
    let root = dir.join("assignments").join(&id);
    for name in ["data", "homes"] {
        ensure_dir(&root.join(name))?;
    }
    let lease = root.join("lease.json");
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_secs()
        + 8 * 3600;
    write(&root.join("client.token"), token.as_bytes())?;
    write(
        &lease,
        json!({"workspace_id":id,"generation":1,"worker_epoch":1,
        "expires_at":expires,"token_sha256":hash(&token)})
        .to_string()
        .as_bytes(),
    )?;
    let config = root.join("config.json");
    // Never infer which source files can be exported. Evidence stays opt-in.
    let label = workspace.file_name().and_then(|s| s.to_str()).filter(|s| {
        s.chars().count() <= 80
            && s.chars()
                .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
    });
    write(&config,json!({"workspace_id":id,"generation":1,"workspace":workspace,"workspace_label":label,
        "state_dir":root.join("data"),"runner_home":root.join("homes"),"lease_file":lease,
        "listen":"127.0.0.1:0","claude_path":launcher,"model_env_file":model,"tools":tools,"allow_followups":true,
        "execution":{"models":{"sonnet":"sonnet","opus":"opus","haiku":"haiku"},"profiles":{
        "review":{"permission_mode":"plan","effort":"high"},"explore":{"read_only":true,"effort":"low"}}}})
        .to_string().as_bytes())?;
    let profile = Profile::new(config, false)?;
    if profile.review.as_ref().is_none_or(|r| r.launch != launch) {
        return Err("launcher_changed");
    }
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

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
