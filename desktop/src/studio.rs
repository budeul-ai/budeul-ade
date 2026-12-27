//! A bookmark, an open listener and a visible view have different lifetimes.
use crate::{
    Result,
    connection::Connection,
    desktop_approval::Launch,
    profile::{self, Profile, SessionFolder},
    registry::{Identity, Registry},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};
use uuid::Uuid;

struct Workspace {
    // Stable only for the life of this validated link, never written to disk.
    instance: String,
    profile: Profile,
    identity: Option<Identity>,
    endpoint: Mutex<Option<String>>,
    restart: Option<Launch>,
    link: Mutex<Connection>,
}

impl Workspace {
    fn endpoint(&self) -> Result<Option<String>> {
        Ok(self.endpoint.lock().map_err(|_| "offline")?.clone())
    }

    /// A failed mutation remains uncertain. Only a later read can replace a
    /// positively exited child, and only with the same private identity.
    fn recover(&self, link: &mut Connection) -> Result<()> {
        let Some(program) = &self.restart else {
            return Ok(());
        };
        if !link.child_exited()? {
            return Ok(());
        }
        self.profile.verify()?;
        if Launch::inspect(&program.workspace, &program.executable)? != *program {
            return Err("launcher_changed");
        }
        let mut next = Connection::start(&program.executable, &self.profile)?;
        if self.identity.is_none() || next.identity()? != self.identity {
            return Err("workspace_replaced");
        }
        self.profile.verify()?;
        *self.endpoint.lock().map_err(|_| "offline")? = next.endpoint().map(str::to_owned);
        *link = next;
        Ok(())
    }
}

struct View {
    id: String,
    key: String,
    last_selection: u64,
    folder: Option<SessionFolder>,
}

#[derive(Default)]
struct Open {
    links: HashMap<String, Arc<Workspace>>,
    view: Option<View>,
    exiting: bool,
}

impl Open {
    fn active(&self, id: &str) -> Result<Arc<Workspace>> {
        let view = self
            .view
            .as_ref()
            .filter(|v| v.id == id)
            .ok_or("stale_connection")?;
        self.links.get(&view.key).cloned().ok_or("no_connection")
    }
}

#[derive(Default)]
pub struct Studio {
    open: Mutex<Open>,
    // Only one switch or disconnect at a time. Polling and MCP requests remain independent.
    changing: Mutex<()>,
}

impl Studio {
    fn state(&self) -> Result<MutexGuard<'_, Open>> {
        self.open.lock().map_err(|_| "offline")
    }

    pub fn list(&self, dir: &Path) -> Result<Vec<Value>> {
        let open = self.state()?;
        let mut result = Registry::load(dir)?.summaries();
        for item in &mut result {
            if let Some(link) = item["key"].as_str().and_then(|k| open.links.get(k)) {
                item["instance"] = json!(link.instance);
                item["mcp"] = json!(link.endpoint()?);
            }
        }
        Ok(result)
    }

    pub fn stage_folder(
        &self,
        dir: &Path,
        view_id: &str,
        path: &Path,
        dialogs: Option<&crate::dialogs::Dialogs>,
    ) -> Result<Value> {
        self.state()?.active(view_id)?;
        let mut folder = SessionFolder::pick(dir, path)?;
        let mut preview = profile::folder_preview(dir, &folder, &Registry::load(dir)?)?;
        if preview["newFolder"] == true
            && let Some(dialogs) = dialogs
        {
            let setup = profile::FolderSetup::choose(dialogs, folder.path()?)?;
            let info =
                setup.preview(&crate::connection::bundled_program()?, dir, folder.path()?)?;
            preview["models"] = info["models"].clone();
            preview["defaultModel"] = info["defaults"]["model"].clone();
            preview["modelCatalog"] = info["model_catalog"].clone();
            folder.path()?;
            folder.setup = Some(setup);
        }
        let mut open = self.state()?;
        let view = open
            .view
            .as_mut()
            .filter(|v| v.id == view_id)
            .ok_or("stale_connection")?;
        view.folder = Some(folder);
        Ok(preview)
    }

    pub fn take_folder(&self, key: &str) -> Result<SessionFolder> {
        let mut open = self.state()?;
        let view = open.view.as_mut().ok_or("no_connection")?;
        view.folder
            .take_if(|f| f.key == key)
            .ok_or("invalid_selection")
    }

    /// Snapshot handles while holding the registry lock. Only verified,
    /// still-open instances contribute a count. Never forward another
    /// workspace's diff, target path, or operator credential to the view.
    pub fn pending_reviews(&self, dir: &Path, id: &str) -> Result<Vec<Value>> {
        let links = {
            let open = self.state()?;
            let active = open.active(id)?;
            open.links
                .iter()
                .filter(|(_, w)| !Arc::ptr_eq(w, &active))
                .map(|(k, w)| (k.clone(), w.clone()))
                .collect::<Vec<_>>()
        };
        let mut results = Vec::new();
        if !links.is_empty() {
            let labels = Registry::load(dir)?.summaries();
            for (key, workspace) in links {
                let Ok(mut link) = workspace.link.try_lock() else {
                    continue;
                };
                if workspace.profile.verify().is_err() {
                    continue;
                }
                if workspace.recover(&mut link).is_err() {
                    continue;
                }
                let Ok(response) = link.call("approval_list", json!({})) else {
                    continue;
                };
                let Some(count) = response["count"].as_u64().filter(|n| (1..=16).contains(n))
                else {
                    continue;
                };
                if workspace.profile.verify().is_err() {
                    continue;
                }
                let open = self.state()?;
                open.active(id)?;
                if open
                    .links
                    .get(&key)
                    .is_some_and(|live| Arc::ptr_eq(&workspace, live))
                    && let Some(row) = labels.iter().find(|row| row["key"] == key)
                {
                    results.push(json!({"key":key,"instance":workspace.instance,"count":count,"name":row["name"]}));
                }
            }
        }
        let open = self.state()?;
        open.active(id)?;
        results.retain(|v| {
            v["key"]
                .as_str()
                .and_then(|key| open.links.get(key))
                .is_some_and(|live| v["instance"] == live.instance)
        });
        results.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        Ok(results)
    }

    pub fn edit(&self, dir: &Path, key: &str, alias: Option<&str>) -> Result<()> {
        let _change = self.changing.try_lock().map_err(|_| "connection_busy")?;
        let open = self.state()?;
        let mut list = Registry::load(dir)?;
        if let Some(name) = alias {
            list.rename(key, name)?;
        } else {
            if open.links.contains_key(key) {
                return Err("workspace_connected");
            }
            list.forget(key);
        }
        list.save(dir)
    }

    pub fn remember(&self, dir: &Path, id: &str, sid: String, sequence: u64) -> Result<()> {
        let mut open = self.state()?;
        let view = open
            .view
            .as_mut()
            .filter(|v| v.id == id)
            .ok_or("stale_connection")?;
        if sequence <= view.last_selection {
            return Ok(());
        }
        let mut list = Registry::load(dir)?;
        list.select(&view.key, sid)?;
        list.save(dir)?;
        view.last_selection = sequence;
        Ok(())
    }

    fn workspace(&self, dir: &Path, program: &Path, profile: Profile) -> Result<Arc<Workspace>> {
        profile.verify()?;
        let tree = profile.local_tree();
        let links: Vec<_> = self.state()?.links.values().cloned().collect();
        for live in links {
            if live.profile == profile {
                if !live.link.lock().map_err(|_| "offline")?.child_exited()? {
                    return Ok(live);
                }
                continue;
            }
            if (!live.profile.attached && live.profile.path == profile.path)
                || tree.is_some_and(|t| live.identity.as_ref().is_some_and(|i| i.tree == t))
            {
                return Err("workspace_connected");
            }
        }
        let restart = if profile.owned_by(dir) {
            Some(Launch::inspect(
                profile.folder().ok_or("invalid_workspace")?,
                program,
            )?)
        } else {
            None
        };
        let mut link = if profile.attached {
            Connection::attach(&profile)?
        } else {
            Connection::start(program, &profile)?
        };
        let identity = link.identity()?;
        if tree.is_some() && identity.as_ref().map(|i| i.tree.as_str()) != tree {
            return Err("workspace_replaced");
        }
        let endpoint = link.endpoint().map(str::to_owned);
        Ok(Arc::new(Workspace {
            instance: Uuid::new_v4().to_string(),
            restart,
            profile,
            identity,
            endpoint: Mutex::new(endpoint),
            link: Mutex::new(link),
        }))
    }

    #[cfg(test)]
    fn connect(
        &self,
        dir: &Path,
        program: &Path,
        choose: impl FnOnce(&Registry) -> Result<Profile>,
    ) -> Result<Value> {
        self.connect_checked(dir, program, choose, Err)
    }

    pub fn connect_checked(
        &self,
        dir: &Path,
        program: &Path,
        choose: impl FnOnce(&Registry) -> Result<Profile>,
        reauthorize: impl FnOnce(&'static str) -> Result<()>,
    ) -> Result<Value> {
        let _change = self.changing.try_lock().map_err(|_| "connection_busy")?;
        let saved = Registry::load(dir)?;
        let profile = choose(&saved)?;
        let workspace = self.workspace(dir, program, profile)?;
        // The operator identity call returns no session data. Require a new
        // decision before reading anything from an unexpected scope.
        if let Err(reason) = saved.verify_scope(&workspace.profile, workspace.identity.as_ref()) {
            reauthorize(reason)?;
        }
        workspace.profile.verify()?;
        let selected = saved.pin(&workspace.profile, workspace.identity.as_ref());
        let initial = workspace.link.lock().map_err(|_| "offline")?.call(
            "state",
            json!({"format":"selection","session_id":selected,"revision":null}),
        )?;
        workspace.profile.verify()?;
        // No global lock is held while picking a file or talking to a process.
        // A failed connection leaves the previous selection and daemon in place.
        let mut open = self.state()?;
        if open.exiting {
            return Err("offline");
        }
        let mut list = Registry::load(dir)?;
        let key = list.activate(
            workspace.profile.clone(),
            workspace.identity.clone(),
            &initial,
        )?;
        if let Some(identity) = &workspace.identity
            && open.links.iter().any(|(k, w)| {
                k != &key && w.identity.as_ref().is_some_and(|i| i.tree == identity.tree)
            })
        {
            return Err("workspace_connected");
        }
        list.save(dir)?;
        // Always rotate the view, including A -> B -> A with an unchanged listener.
        let id = Uuid::new_v4().to_string();
        let previous = open.links.insert(key.clone(), workspace.clone());
        open.view = Some(View {
            id: id.clone(),
            key: key.clone(),
            last_selection: 0,
            folder: None,
        });
        drop(open);
        let replaced = previous
            .as_ref()
            .filter(|p| p.instance != workspace.instance)
            .map(|p| p.instance.clone());
        drop(previous);
        Ok(
            json!({"id":id,"key":key,"instance":workspace.instance,"attached":workspace.profile.attached,
            "folder":workspace.profile.folder(),
            "mcp":workspace.endpoint()?,"initial":initial,"replaced":replaced}),
        )
    }

    pub fn operation(&self, id: &str, name: &str, args: Value) -> Result<Value> {
        let workspace = self.state()?.active(id)?;
        let mut link = workspace.link.lock().map_err(|_| "offline")?;
        // Check once after waiting for the pipe and again before returning its result.
        self.state()?.active(id)?;
        // A changed file is never followed by polling, a queued mutation or a retry.
        workspace.profile.verify()?;
        if name == "state" {
            workspace.recover(&mut link)?;
        }
        let mut result = link.call(name, args)?;
        self.state()?.active(id)?;
        if name == "state" && workspace.restart.is_some() && result.is_object() {
            result["mcp"] = json!(workspace.endpoint()?);
        }
        Ok(result)
    }

    pub fn disconnect(&self, dir: &Path, key: &str, instance: &str) -> Result<()> {
        let _change = self.changing.try_lock().map_err(|_| "connection_busy")?;
        let mut open = self.state()?;
        if !open.links.get(key).is_some_and(|w| w.instance == instance) {
            return Err("stale_connection");
        }
        if open.view.as_ref().is_some_and(|v| v.key == key) {
            let mut list = Registry::load(dir)?;
            list.clear_active();
            list.save(dir)?;
            open.view = None;
        }
        let removed = open.links.remove(key);
        drop(open);
        drop(removed);
        Ok(())
    }

    pub fn shutdown(&self) {
        if let Ok(mut open) = self.open.lock() {
            open.exiting = true;
            open.view = None;
            let links = std::mem::take(&mut open.links);
            drop(open);
            drop(links);
        }
    }
}

#[cfg(test)]
#[path = "studio_tests.rs"]
mod tests;
