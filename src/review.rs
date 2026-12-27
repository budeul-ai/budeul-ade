//! Private, short-lived approval evidence. Never include raw tool input, a
//! provider request ID, or a diff in ordinary events, history, or receipts.
use crate::{
    Result,
    config::{Config, digest, private_json_bounded},
    evidence::{Filter, read_one},
};
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    time::Duration,
};

const LIMIT: usize = 8192;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    before: Option<String>,
    pub diff: String,
}
impl Preview {
    pub fn build(
        cfg: &Config,
        filter: &Filter,
        path: &str,
        propose: impl FnOnce(&str) -> Option<String>,
    ) -> Option<Self> {
        let old = read_one(&cfg.workspace, path, filter).ok()?;
        let previous = old.as_deref().unwrap_or("");
        let after = propose(previous)?;
        if after.len() > 65536 || !filter.safe(&after) || previous == after {
            return None;
        }
        let from = if old.is_some() {
            format!("a/{path}")
        } else {
            "/dev/null".into()
        };
        let to = format!("b/{path}");
        let diff = TextDiff::configure()
            .timeout(Duration::from_millis(40))
            .diff_lines(previous, &after)
            .unified_diff()
            .context_radius(0)
            .header(&from, &to)
            .to_string();
        if diff.is_empty() || diff.len() > LIMIT || !filter.safe(&diff) {
            return None;
        }
        Some(Self {
            before: old.map(digest),
            diff,
        })
    }
    pub fn unchanged(&self, cfg: &Config, target: &str) -> bool {
        let Ok(env) = cfg.model_env() else {
            return false;
        };
        let filter = Filter::new(cfg, &env);
        filter.safe(&self.diff)
            && read_one(&cfg.workspace, target, &filter)
                .is_ok_and(|current| current.map(digest) == self.before)
    }
    pub fn store(&self, cfg: &Config, id: &str) -> Result<PrivateCopy> {
        let path = location(cfg, id);
        let bytes = serde_json::to_vec(self).map_err(|_| crate::Error::PreviewUnavailable)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| crate::Error::PreviewUnavailable)?;
        let guard = PrivateCopy {
            path,
            hash: digest(&bytes),
        };
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| crate::Error::PreviewUnavailable)?;
        Ok(guard)
    }
    pub fn load(cfg: &Config, id: &str, expected: &str) -> Result<Self> {
        let data: Self = private_json_bounded(&location(cfg, id), 32768)
            .map_err(|_| crate::Error::PreviewUnavailable)?;
        if digest(serde_json::to_vec(&data).map_err(|_| crate::Error::PreviewUnavailable)?)
            != expected
        {
            return Err(crate::Error::PreviewUnavailable);
        }
        Ok(data)
    }
}
pub struct PrivateCopy {
    path: PathBuf,
    pub hash: String,
}
fn location(cfg: &Config, id: &str) -> PathBuf {
    cfg.state_dir.join(format!("preview-{}.json", digest(id)))
}
pub fn remove(cfg: &Config, id: &str) {
    let _ = fs::remove_file(location(cfg, id));
}
impl Drop for PrivateCopy {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
