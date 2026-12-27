//! Local operator only. Publish credentials before the lease, under a writer lock.
//! A crash can leave an unused new credential, never an active undelivered one.
use crate::{
    Result,
    config::{Config, Lease, digest, now},
    store,
};
use serde_json::json;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const USAGE: crate::Error = crate::Error::InvalidLeaseArguments;
const IO: crate::Error = crate::Error::LeasePublishFailed;

fn number(s: &OsString) -> Result<i64> {
    s.to_str().and_then(|v| v.parse().ok()).ok_or(USAGE)
}

pub(crate) fn destination(cfg: &Config, path: &Path, private: bool) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err(crate::Error::InvalidLeaseDestination);
    }
    let parent = path.parent().ok_or(IO)?.canonicalize().map_err(|_| IO)?;
    let m = parent.metadata().map_err(|_| IO)?;
    if parent.starts_with(&cfg.workspace)
        || parent.starts_with(&cfg.runner_home)
        || cfg
            .checks
            .as_ref()
            .is_some_and(|checks| parent.starts_with(&checks.root))
        || (private && (m.uid() != nix::unistd::Uid::effective().as_raw() || m.mode() & 0o077 != 0))
    {
        return Err(crate::Error::InvalidLeaseDestination);
    }
    Ok(parent.join(path.file_name().ok_or(IO)?))
}

fn sync_parent(path: &Path) -> Result<()> {
    File::open(path.parent().ok_or(IO)?)
        .and_then(|f| f.sync_all())
        .map_err(|_| IO)
}

pub(crate) fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| IO)?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|_| IO)?;
    sync_parent(path)
}

fn publish(path: &Path, lease: &Lease) -> Result<()> {
    let tmp = path.with_file_name(format!(".lease-{}", Uuid::new_v4()));
    create(&tmp, &serde_json::to_vec(lease).map_err(|_| IO)?)?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(tmp);
        return Err(IO);
    }
    sync_parent(path)
}

pub fn command(args: &[OsString]) -> Result<()> {
    let [operation, flag, config, rest @ ..] = args else {
        return Err(USAGE);
    };
    if flag != "--config" {
        return Err(USAGE);
    }
    let cfg = Config::inspect(Path::new(config))?;
    let path = destination(&cfg, cfg.managed_file()?, false)?;
    let _guard = store::lock(&cfg, "lease.lock")?.ok_or(crate::Error::LeaseUpdateBusy)?;
    let mut lease = cfg.inspect_lease()?;
    let last = store::execution_status(&cfg)?;
    if operation != "status" {
        let [expect, workspace, generation, epoch, expiry, options @ ..] = rest else {
            return Err(USAGE);
        };
        if expect != "--expect"
            || workspace.to_str() != Some(&cfg.workspace_id)
            || number(generation)? != cfg.generation
            || number(epoch)? != lease.worker_epoch
            || number(expiry)? != lease.expires_at
        {
            return Err(crate::Error::StaleLease);
        }
        if lease.expires_at == 0 {
            return Err(crate::Error::LeaseRevoked);
        }
        match (operation.to_str(), options) {
            (Some("revoke"), []) => {
                lease.expires_at = 0;
                lease.token_sha256 = "0".repeat(64);
            }
            (Some("renew"), [until, end]) if until == "--until" => {
                let end = number(end)?;
                if lease.expires_at <= now() || end <= lease.expires_at {
                    return Err(crate::Error::InvalidRenewal);
                }
                lease.expires_at = end;
            }
            (Some("handoff"), [until, end, out, file])
                if until == "--until" && out == "--token-out" =>
            {
                let end = number(end)?;
                if end <= now() {
                    return Err(crate::Error::InvalidExpiry);
                }
                lease.worker_epoch = lease
                    .worker_epoch
                    .checked_add(1)
                    .ok_or(crate::Error::EpochExhausted)?;
                let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                lease.expires_at = end;
                lease.token_sha256 = digest(&token);
                let file = destination(&cfg, Path::new(file), true)?;
                create(&file, format!("{token}\n").as_bytes())
                    .map_err(|_| crate::Error::CredentialDeliveryFailed)?;
            }
            _ => return Err(USAGE),
        }
        publish(&path, &lease)?;
    } else if !rest.is_empty() {
        return Err(USAGE);
    }
    let state = if lease.expires_at == 0 {
        "revoked"
    } else if lease.expires_at <= now() {
        "expired"
    } else {
        "active"
    };
    println!(
        "{}",
        json!({"workspace_id":cfg.workspace_id,"generation":cfg.generation,
        "worker_epoch":lease.worker_epoch,"expires_at":lease.expires_at,"state":state,"last_turn":last})
    );
    Ok(())
}

/// An optional listener-local capability for configuring public model/profile
/// choices. The file does not contain a worker or reviewer bearer.
pub struct SettingsKey {
    grant: crate::config::Grant,
    hash: String,
}
impl SettingsKey {
    pub fn issue(cfg: &Config, path: &Path) -> Result<Self> {
        let mut grant = cfg.owner_grant()?;
        grant.role = crate::config::Role::Settings;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let target = destination(cfg, path, true)?;
        create(&target, format!("{token}\n").as_bytes())?;
        Ok(Self {
            grant,
            hash: digest(&token),
        })
    }
    pub fn authenticate(&self, bearer: &str, lease: &Lease) -> Option<crate::config::Grant> {
        use subtle::ConstantTimeEq;
        (lease.permits(&self.grant)
            && bool::from(digest(bearer).as_bytes().ct_eq(self.hash.as_bytes())))
        .then(|| self.grant.clone())
    }
}
