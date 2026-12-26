//! Native operator choices. Persist paths and fingerprints only, never model credentials.
use crate::{Result, registry::Registry};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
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
        let fingerprint = hash(private_file(&path)?);
        Ok(Self {
            path,
            attached,
            fingerprint,
        })
    }
    pub fn local_tree(&self) -> Result<Option<String>> {
        if self.attached {
            return Ok(None);
        }
        let cfg: serde_json::Value =
            serde_json::from_slice(&private_file(&self.path)?).map_err(|_| IO)?;
        let folder = cfg["workspace"].as_str().ok_or("invalid_workspace")?;
        let m = fs::metadata(folder).map_err(|_| "invalid_workspace")?;
        Ok(Some(hash(format!("tree:{}:{}", m.dev(), m.ino()))))
    }
    pub fn verify(&self) -> Result<()> {
        if self.fingerprint != hash(private_file(&self.path)?) {
            return Err("profile_changed");
        }
        Ok(())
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

pub fn choose(kind: &str, dir: &Path, registry: &Registry) -> Result<Profile> {
    let (title, ext, attached) = match kind {
        "attach" => ("실행 중인 ADE의 open.html 선택", "html", true),
        "local" => ("신뢰하는 ADE 설정 파일 선택", "json", false),
        "folder" => return new_project(dir, registry),
        _ => return Err("invalid_selection"),
    };
    let path = FileDialog::new()
        .set_title(title)
        .add_filter("budeul ADE", &[ext])
        .pick_file()
        .ok_or("dismissed")?;
    confirm_file(path, attached)
}

fn confirm_file(path: PathBuf, attached: bool) -> Result<Profile> {
    let profile = Profile::new(path, attached)?;
    if !attached {
        let ok=MessageDialog::new().set_level(MessageLevel::Warning)
            .set_title("이 설정으로 ADE를 실행할까요?")
            .set_description(format!("{}\n\n설정에 지정된 실행 파일과 권한을 사용합니다. 직접 준비한 신뢰할 수 있는 설정만 여세요.",profile.path.display()))
            .set_buttons(MessageButtons::OkCancel).show();
        if ok != MessageDialogResult::Ok {
            return Err("dismissed");
        }
    }
    Ok(profile)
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

fn new_project(dir: &Path, registry: &Registry) -> Result<Profile> {
    let workspace = FileDialog::new()
        .set_title("신뢰하는 프로젝트 폴더 선택")
        .pick_folder()
        .ok_or("dismissed")?
        .canonicalize()
        .map_err(|_| IO)?;
    if workspace.parent().is_none() || dir.starts_with(&workspace) || workspace.starts_with(dir) {
        return Err("invalid_workspace");
    }
    if let Some(profile) = registry.for_folder(&workspace)? {
        return Ok(profile.clone());
    }
    if let Some(path) = existing_project(dir, &workspace)? {
        return confirm_file(path, false);
    }
    let access=MessageDialog::new().set_level(MessageLevel::Warning).set_title("Claude Code 접근 권한")
        .set_description(format!("{}\n\n신뢰하는 폴더만 사용하세요. 아래 선택은 실제 파일에 적용됩니다. Bash는 허용하지 않습니다. 다음 단계에서 계정 전용 모델 환경 JSON을 선택합니다.",workspace.display()))
        .set_buttons(MessageButtons::YesNoCancelCustom("읽기 전용".into(),"편집 허용".into(),"취소".into())).show();
    let tools = match access {
        MessageDialogResult::Custom(s) if s == "읽기 전용" => "read",
        MessageDialogResult::Custom(s) if s == "편집 허용" => "edit",
        _ => return Err("dismissed"),
    };
    let model = FileDialog::new()
        .set_title("운영자 전용 모델 환경 JSON 선택 (0600)")
        .add_filter("JSON", &["json"])
        .pick_file()
        .ok_or("dismissed")?;
    private_file(&model)?;
    if model
        .canonicalize()
        .map_err(|_| IO)?
        .starts_with(&workspace)
    {
        return Err("invalid_workspace");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or(IO)?;
    let launcher = [
        home.join(".local/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .or_else(|| {
        FileDialog::new()
            .set_title("Claude Code 실행 파일 선택")
            .pick_file()
    })
    .ok_or("launcher_missing")?;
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
        "listen":"127.0.0.1:0","claude_path":launcher,"model_env_file":model,"tools":tools,"allow_followups":true})
        .to_string().as_bytes())?;
    Profile::new(config, false)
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
