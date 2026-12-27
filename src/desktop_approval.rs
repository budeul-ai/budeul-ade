//! Shared by the native picker and bundled daemon. A confirmation is valid
//! only for the file bytes and the same resolved working tree and executable.
type Result<T> = std::result::Result<T, &'static str>;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub workspace: PathBuf,
    pub executable: PathBuf,
    pub tree: String,
    pub program: String,
}

impl Launch {
    pub fn inspect(workspace: &Path, executable: &Path) -> Result<Self> {
        if !workspace.is_absolute() || !executable.is_absolute() {
            return Err("expected_absolute_file");
        }
        let workspace = workspace.canonicalize().map_err(|_| "invalid_workspace")?;
        let executable = executable
            .canonicalize()
            .map_err(|_| "configured_file_missing")?;
        let root = fs::metadata(&workspace).map_err(|_| "invalid_workspace")?;
        let binary = fs::metadata(&executable).map_err(|_| "configured_file_missing")?;
        if !root.is_dir() || !binary.is_file() {
            return Err("invalid_workspace");
        }
        let tree = hex::encode(Sha256::digest(format!(
            "tree:{}:{}",
            root.dev(),
            root.ino()
        )));
        let program = hex::encode(Sha256::digest(format!(
            "{}:{}:{}:{}:{}",
            binary.dev(),
            binary.ino(),
            binary.ctime(),
            binary.ctime_nsec(),
            binary.len()
        )));
        Ok(Self {
            workspace,
            executable,
            tree,
            program,
        })
    }

    pub fn approval(&self, config_hash: &str) -> Result<String> {
        let bytes = serde_json::to_vec(&(config_hash, self)).map_err(|_| "profile_changed")?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}
