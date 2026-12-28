//! A caller grant is distinct from the assignment binding, a provider
//! conversation ID and the supervisor's exclusive execution lock.
use crate::{
    Error, Result,
    config::{Config, Lease, digest},
    lease::SettingsKey,
};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Managed,
    Local,
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Role {
    #[default]
    Worker,
    Reviewer,
    Settings,
    Operator,
}

/// Operator-selected additions to the default worker client. Grant scope and
/// the independent execution / sharing policies are enforced separately.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerFeature {
    Sessions,
    Events,
    Settings,
    ApprovalStatus,
    LegacyResume,
}

pub const EVENTS: &str = "ade://workspace/events";
pub const TURN_STATUS: &str = "ade://workspace/turn-status";
pub const APPROVALS: &str = "ade://workspace/approvals";

// A request keeps only the verified fingerprint. The bearer is discarded at entry.
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    #[serde(default)]
    pub role: Role,
    pub epoch: i64,
    proof: String,
}

impl Grant {
    pub fn role_name(&self) -> &'static str {
        match self.role {
            Role::Worker => "worker",
            Role::Reviewer => "reviewer",
            Role::Settings => "settings",
            Role::Operator => "operator",
        }
    }

    /// Shared by discovery and dispatch. Argument-dependent restrictions and
    /// the current grant are checked again on each call.
    pub fn authorize_tool(&self, cfg: &Config, name: &str) -> Result<()> {
        match self.role {
            Role::Operator => Ok(()),
            Role::Settings => match name {
                "workspace_capabilities" | "workspace_settings" => Ok(()),
                _ => Err(Error::SettingsOnly),
            },
            Role::Reviewer => match name {
                "workspace_capabilities"
                | "session_list"
                | "session_history"
                | "turn_read"
                | "workspace_events"
                | "approval_list"
                | "approval_read"
                | "approval_respond" => Ok(()),
                _ => Err(Error::ReviewerReadOnly),
            },
            Role::Worker => {
                use WorkerFeature::*;
                let has = |feature| cfg.worker_features.contains(&feature);
                let enabled = match name {
                    "workspace_capabilities"
                    | "session_open"
                    | "turn_start"
                    | "turn_read"
                    | "turn_cancel" => true,
                    "session_list" => has(Sessions) || has(LegacyResume),
                    "session_history" | "session_close" => has(Sessions),
                    "workspace_events" => has(Events),
                    "session_settings" | "workspace_settings" => has(Settings),
                    "session_resume" => has(LegacyResume),
                    "approval_list" => has(ApprovalStatus),
                    "approval_read" | "approval_respond" => return Err(Error::ApprovalForbidden),
                    "exec_command" => {
                        return cfg
                            .commands
                            .as_ref()
                            .map(|_| ())
                            .ok_or(Error::CommandsDisabled);
                    }
                    "check_start" => {
                        return cfg.checks.as_ref().map(|_| ()).ok_or(Error::ChecksDisabled);
                    }
                    "turn_followup" => {
                        return cfg
                            .allow_followups
                            .then_some(())
                            .ok_or(Error::QueueDisabled);
                    }
                    "workspace_files" | "workspace_read" => {
                        return cfg
                            .mcp_workspace_files
                            .then_some(())
                            .ok_or(Error::WorkspaceFileUnavailable);
                    }
                    "artifact_read" => {
                        return (!cfg.mcp_artifacts.is_empty())
                            .then_some(())
                            .ok_or(Error::ArtifactUnavailable);
                    }
                    _ => return Err(Error::UnknownTool),
                };
                enabled.then_some(()).ok_or(Error::ToolDisabled)
            }
        }
    }

    pub fn resources(&self, cfg: &Config) -> Vec<&'static str> {
        [
            (EVENTS, "workspace_events"),
            (TURN_STATUS, "workspace_events"),
            (APPROVALS, "approval_list"),
        ]
        .into_iter()
        .filter_map(|(uri, tool)| self.authorize_tool(cfg, tool).ok().map(|_| uri))
        .collect()
    }

    pub(crate) fn client(role: Role, proof: String) -> Self {
        Self {
            role,
            epoch: 1,
            proof,
        }
    }
    pub(crate) fn fingerprint(&self) -> &str {
        &self.proof
    }
    pub fn can_manage(&self) -> bool {
        matches!(self.role, Role::Settings | Role::Operator)
    }
    pub fn can_review(&self) -> bool {
        matches!(self.role, Role::Reviewer | Role::Operator)
    }
    /// An equality hint for a private operator view. It never authorizes a request.
    pub fn view_scope(&self, cfg: &Config) -> Result<String> {
        Ok(digest(format!(
            "view:{}:{}:{}",
            cfg.binding()?,
            self.epoch,
            self.proof
        )))
    }
}

impl Lease {
    /// Only an explicit local operator launch can create the separate browser capability.
    pub fn operator_grant(&self) -> Grant {
        Grant {
            role: Role::Operator,
            epoch: self.worker_epoch,
            proof: self.token_sha256.clone(),
        }
    }

    pub fn authenticate(&self, bearer: &str) -> Option<Grant> {
        if !(32..=512).contains(&bearer.len()) || !bearer.bytes().all(|c| c.is_ascii_graphic()) {
            return None;
        }
        let proof = digest(bearer);
        bool::from(self.token_sha256.as_bytes().ct_eq(proof.as_bytes())).then_some(Grant {
            role: Role::Worker,
            epoch: self.worker_epoch,
            proof,
        })
    }

    pub fn permits(&self, grant: &Grant) -> bool {
        self.worker_epoch == grant.epoch
            && bool::from(self.token_sha256.as_bytes().ct_eq(grant.proof.as_bytes()))
    }

    pub fn valid_at(self, at: i64) -> Result<Self> {
        if self.expires_at <= at {
            return Err(Error::LeaseInvalidOrExpired);
        }
        Ok(self)
    }
}

/// Only the listener owns an authentication reader. Jobs carry the verified
/// fingerprint over their private pipe and recheck it inside the claim.
pub(crate) enum ListenerAccess {
    Managed(Option<SettingsKey>),
    Local(crate::store::access::Verifier),
}
impl ListenerAccess {
    pub fn open(cfg: &Config, settings: Option<&std::path::Path>) -> Result<Self> {
        if cfg.local() {
            if settings.is_some() {
                return Err(Error::ManagedOnly);
            }
            return Ok(Self::Local(crate::store::access::Verifier::open(cfg)?));
        }
        Ok(Self::Managed(
            settings
                .map(|path| SettingsKey::issue(cfg, path))
                .transpose()?,
        ))
    }

    pub fn authenticate(&self, cfg: &Config, bearer: &str) -> Option<Grant> {
        match self {
            Self::Local(reader) => reader.authenticate(cfg, bearer),
            Self::Managed(key) => cfg.authenticate_managed(bearer, key.as_ref()),
        }
    }

    pub fn permits(&self, cfg: &Config, grant: &Grant) -> Result<bool> {
        match self {
            Self::Local(reader) => reader.permits(cfg, grant),
            Self::Managed(_) => cfg.permits(grant),
        }
    }
}

impl Config {
    pub fn local(&self) -> bool {
        self.access == Access::Local
    }
    pub fn managed_file(&self) -> Result<&std::path::Path> {
        self.lease_file.as_deref().ok_or(Error::ManagedOnly)
    }

    fn authenticate_managed(
        &self,
        bearer: &str,
        settings_key: Option<&SettingsKey>,
    ) -> Option<Grant> {
        let lease = self.lease().ok()?;
        if let Some(primary) = lease.authenticate(bearer) {
            return Some(primary);
        }
        if let Some(key) = settings_key
            && let Some(grant) = key.authenticate(bearer, &lease)
        {
            return Some(grant);
        }
        let (token, secret) = bearer.rsplit_once('.')?;
        let expected = self.execution.approval_sha256.as_ref()?;

        if !(32..=256).contains(&secret.len())
            || !bool::from(
                expected
                    .as_bytes()
                    .ct_eq(crate::config::digest(secret).as_bytes()),
            )
        {
            return None;
        }
        let mut grant = lease.authenticate(token)?;
        grant.role = crate::config::Role::Reviewer;
        Some(grant)
    }

    pub fn owner_grant(&self) -> Result<Grant> {
        if self.local() {
            return Ok(Grant {
                role: Role::Operator,
                epoch: 1,
                proof: digest(format!("local-owner-v1:{}", self.binding()?)),
            });
        }
        Ok(self.lease()?.operator_grant())
    }
    pub fn permits(&self, grant: &Grant) -> Result<bool> {
        self.permits_in(None, grant)
    }
    pub fn permits_in(&self, db: Option<&rusqlite::Connection>, grant: &Grant) -> Result<bool> {
        if self.local() {
            if grant.role != Role::Operator {
                return crate::store::access::permits(self, db, grant);
            }
            let owner = self.owner_grant()?;
            return Ok(grant.epoch == owner.epoch
                && bool::from(owner.proof.as_bytes().ct_eq(grant.proof.as_bytes())));
        }
        Ok(self.lease()?.permits(grant))
    }
    pub fn runtime_epoch(&self) -> Result<i64> {
        if self.local() {
            return Ok(1);
        }
        Ok(self.lease()?.worker_epoch)
    }
    pub fn approval_deadline(&self, deadline: i64) -> Result<i64> {
        if self.local() {
            return Ok(deadline);
        }
        Ok(deadline.min(self.lease()?.expires_at))
    }
    pub fn running_grant(&self, grant: &Grant) -> Result<bool> {
        // After dispatch the local supervisor owns the running turn. Each
        // pending approval and queued child still needs its own authorization.
        if self.local() {
            return Ok(true);
        }
        self.permits(grant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn managed(until: i64) -> Lease {
        serde_json::from_value(
            serde_json::json!({"workspace_id":"dev","generation":4,"worker_epoch":9,
            "expires_at":until,"token_sha256":digest("x".repeat(48))}),
        )
        .unwrap()
    }
    #[test]
    fn expiration_is_inclusive_and_renewal_preserves_the_same_controller() {
        let current = managed(100).valid_at(99).unwrap();
        let grant = current.authenticate(&"x".repeat(48)).unwrap();
        assert!(managed(500).valid_at(400).unwrap().permits(&grant));
        assert!(managed(100).valid_at(100).is_err());
        assert!(managed(0).valid_at(99).is_err());
        let mut next = managed(500);
        next.worker_epoch += 1;
        assert!(!next.permits(&grant));
    }
}
