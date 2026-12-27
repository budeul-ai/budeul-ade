//! Storage decides whether this request has already committed. The application
//! starts a newly reserved operation once, outside the database lock.
use crate::{
    Result,
    command::{Action, Reply},
    config::{Config, Grant},
    runner,
    store::{Committed, Store},
};
use std::sync::Mutex;

pub fn execute(db: &Mutex<Store>, cfg: &Config, grant: &Grant, action: Action) -> Result<Reply> {
    if cfg.local() && grant.role == crate::config::Role::Reviewer {
        match &action {
            Action::Read(a) if a.view != Some(crate::command::View::Status) => {
                return Err(crate::Error::ReviewerReadOnly);
            }
            Action::History(a) if a.include_answers => return Err(crate::Error::ReviewerReadOnly),
            _ => (),
        }
    }
    // A reviewer credential has a separate, read-and-decide-only tool surface.
    if grant.role == crate::config::Role::Reviewer
        && !matches!(
            action,
            Action::Review(_)
                | Action::Approvals(_)
                | Action::Decide(_)
                | Action::Read(_)
                | Action::Capabilities(_)
                | Action::List(_)
                | Action::History(_)
                | Action::Events(_)
        )
    {
        return Err(crate::Error::ReviewerReadOnly);
    }
    if grant.role == crate::config::Role::Settings
        && !matches!(action, Action::Workspace(_) | Action::Capabilities(_))
    {
        return Err(crate::Error::SettingsOnly);
    }

    let Committed { reply, launch } = db
        .lock()
        .map_err(|_| crate::Error::StorageUnavailable)?
        .commit(cfg, grant, action)?;
    if let Some((effective, pending)) = launch {
        runner::launch(effective, grant.clone(), pending.id, pending.prompt)?;
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        command::{Open, Start},
        config::{digest, now},
    };
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn a_crash_after_commit_cannot_authorize_a_second_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let token = uuid::Uuid::new_v4().to_string();
        let lease = path.join("lease.json");
        fs::write(&lease,json!({"workspace_id":"test","generation":1,"worker_epoch":1,"expires_at":now()+120,"token_sha256":digest(&token)}).to_string()).unwrap();
        fs::set_permissions(&lease, fs::Permissions::from_mode(0o600)).unwrap();
        for name in ["work", "data", "homes"] {
            fs::create_dir(path.join(name)).unwrap();
        }
        let cfg:Config=serde_json::from_value(json!({"listen":"127.0.0.1:0","workspace_id":"test","generation":1,
            "workspace":path.join("work"),"state_dir":path.join("data"),"runner_home":path.join("homes"),
            "lease_file":lease,"claude_path":"/unused"})).unwrap();
        let grant = cfg.lease().unwrap().authenticate(&token).unwrap();
        let mut db = Store::initialize(&cfg).unwrap();
        let open = db
            .commit(
                &cfg,
                &grant,
                Action::Open(Open {
                    request_id: "s".into(),
                    label: None,
                    profile: None,
                    options: Default::default(),
                }),
            )
            .unwrap();
        let Reply::Value(session) = open.reply else {
            panic!("missing session")
        };
        let start = || {
            Action::Start(Start {
                session_id: session["session_id"].as_str().unwrap().to_owned(),
                request_id: "r".into(),
                prompt: "once".into(),
                profile: None,
                options: Default::default(),
            })
        };
        let effect = db.commit(&cfg, &grant, start()).unwrap().launch.unwrap();
        let id = effect.1.id.clone();
        drop(effect);
        assert!(db.commit(&cfg, &grant, start()).unwrap().launch.is_none());
        drop(db);
        let mut reopened = Store::initialize(&cfg).unwrap();
        let retry = reopened.commit(&cfg, &grant, start()).unwrap();
        assert!(retry.launch.is_none());
        let Reply::Value(row) = retry.reply else {
            panic!("missing turn")
        };
        assert_eq!(row["turn_id"], id);
        assert_eq!(row["status"], "unknown");
    }
}
