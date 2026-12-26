//! Native operator choices. Persist paths and fingerprints only, never model credentials.
use crate::Result;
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
    f.take(32769).read_to_end(&mut data).map_err(|_| IO)?;
    if data.len() > 32768 {
        return Err(PRIVATE);
    }
    Ok(data)
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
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
fn hash(bytes: impl AsRef<[u8]>) -> String {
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
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join("connection.json");
        if !file.exists() {
            return Err("no_connection");
        }
        let saved: Self = serde_json::from_slice(&private_file(&file)?).map_err(|_| IO)?;
        if saved.fingerprint != hash(private_file(&saved.path)?) {
            return Err("profile_changed");
        }
        Ok(saved)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        let tmp = dir.join(format!(".connection-{}", Uuid::new_v4()));
        write(&tmp, &serde_json::to_vec(self).map_err(|_| IO)?)?;
        fs::rename(tmp, dir.join("connection.json")).map_err(|_| IO)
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

pub fn choose(kind: &str, dir: &Path) -> Result<Profile> {
    let (title, ext, attached) = match kind {
        "attach" => ("실행 중인 ADE의 open.html 선택", "html", true),
        "local" => ("신뢰하는 ADE 설정 파일 선택", "json", false),
        "folder" => return new_project(dir),
        _ => return Err("invalid_selection"),
    };
    let path = FileDialog::new()
        .set_title(title)
        .add_filter("budeul ADE", &[ext])
        .pick_file()
        .ok_or("dismissed")?;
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

fn new_project(dir: &Path) -> Result<Profile> {
    let workspace = FileDialog::new()
        .set_title("신뢰하는 프로젝트 폴더 선택")
        .pick_folder()
        .ok_or("dismissed")?
        .canonicalize()
        .map_err(|_| IO)?;
    if workspace.parent().is_none() || dir.starts_with(&workspace) || workspace.starts_with(dir) {
        return Err("invalid_workspace");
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
