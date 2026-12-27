//! Local bookmarks only. A profile is not an authorization to use any other
//! assignment. Session pins are scoped to a verified lease and working tree.
use crate::{
    Result,
    profile::{Profile, hash, private_file, read_private, write},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt, path::Path};
use uuid::Uuid;

const IO: &str = "registry_unavailable";
const LIMIT: u64 = 1024 * 1024;
const FILE: &str = "workspaces.json";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub scope: String,
    pub tree: String,
}

impl Identity {
    pub fn validate(&self) -> Result<()> {
        if [&self.scope, &self.tree]
            .iter()
            .all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            Ok(())
        } else {
            Err("invalid_connection")
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub profile: Profile,
    pub identity: Option<Identity>,
    label: String,
    alias: Option<String>,
    selected: Option<String>,
    #[serde(default)]
    editable: Option<bool>,
}

impl Entry {
    fn new(profile: Profile) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            profile,
            identity: None,
            label: "이전 작업 공간".into(),
            alias: None,
            selected: None,
            editable: None,
        }
    }
    fn summary(&self) -> Value {
        // Only a locally reviewed workspace has a directory known to this app.
        // Never derive one from an external listener's label or connection file.
        json!({"key":self.id,"name":self.alias.as_ref().unwrap_or(&self.label),
            "attached":self.profile.attached,"editable":self.editable,"folder":self.profile.folder()})
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    version: u8,
    active: Option<String>,
    entries: Vec<Entry>,
}

impl Registry {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        if path.try_exists().map_err(|_| IO)? {
            let list: Self =
                serde_json::from_slice(&read_private(&path, LIMIT)?).map_err(|_| IO)?;
            if list.version != 1 {
                return Err(IO);
            }
            return Ok(list);
        }
        let mut list = Self {
            version: 1,
            active: None,
            entries: vec![],
        };
        let old = dir.join("connection.json");
        if old.try_exists().map_err(|_| IO)? {
            let entry = Entry::new(serde_json::from_slice(&private_file(&old)?).map_err(|_| IO)?);
            list.active = Some(entry.id.clone());
            list.entries.push(entry);
            list.save(dir)?;
        }
        Ok(list)
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self).map_err(|_| IO)?;
        if bytes.len() as u64 > LIMIT {
            return Err("registry_full");
        }
        let tmp = dir.join(format!(".workspaces-{}", Uuid::new_v4()));
        let result =
            write(&tmp, &bytes).and_then(|_| fs::rename(&tmp, dir.join(FILE)).map_err(|_| IO));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
    pub fn summaries(&self) -> Vec<Value> {
        self.entries.iter().map(Entry::summary).collect()
    }
    pub fn by_path(&self, path: &Path) -> Option<&Profile> {
        self.entries
            .iter()
            .find(|e| e.profile.path == path)
            .map(|e| &e.profile)
    }

    // Reject a different owner before sending a saved pin or reading content.
    pub fn verify_scope(&self, profile: &Profile, identity: Option<&Identity>) -> Result<()> {
        let Some(known) = self
            .entries
            .iter()
            .find(|e| e.profile.path == profile.path)
            .and_then(|e| e.identity.as_ref())
        else {
            return Ok(());
        };
        match identity {
            Some(current) if current == known => Ok(()),
            Some(current) if current.tree != known.tree => Err("workspace_replaced"),
            Some(_) => Err("scope_changed"),
            None => Err("unverified_workspace"),
        }
    }
    pub fn get(&self, key: Option<&str>) -> Result<&Entry> {
        let id = key.or(self.active.as_deref()).ok_or("no_connection")?;
        self.entries
            .iter()
            .find(|e| e.id == id)
            .ok_or("no_connection")
    }
    pub fn for_folder(&self, folder: &Path) -> Result<Option<&Profile>> {
        let m = fs::metadata(folder).map_err(|_| "invalid_workspace")?;
        let tree = hash(format!("tree:{}:{}", m.dev(), m.ino()));
        Ok(self
            .entries
            .iter()
            .find(|e| e.identity.as_ref().is_some_and(|i| i.tree == tree))
            .map(|e| &e.profile))
    }

    fn matching(&self, profile: &Profile, identity: Option<&Identity>) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.profile.path == profile.path
                || (identity.is_some() && e.identity.as_ref() == identity)
        })
    }

    pub fn pin(&self, profile: &Profile, identity: Option<&Identity>) -> Option<&str> {
        let identity = identity?;
        let entry = &self.entries[self.matching(profile, Some(identity))?];
        if entry.identity.as_ref() != Some(identity) {
            return None;
        }
        entry.selected.as_deref()
    }

    pub fn activate(
        &mut self,
        profile: Profile,
        identity: Option<Identity>,
        state: &Value,
    ) -> Result<String> {
        let sessions = state["sessions"].as_array().ok_or("invalid_connection")?;
        let mut entry = match self.matching(&profile, identity.as_ref()) {
            Some(i) => self.entries.remove(i),
            None => Entry::new(profile.clone()),
        };
        if identity.is_none()
            || entry.identity != identity
            || !sessions
                .iter()
                .any(|s| s["id"].as_str() == entry.selected.as_deref())
        {
            entry.selected = None;
        }
        if entry.identity != identity {
            entry.alias = None
        }
        entry.label = state["workspace"]
            .as_str()
            .filter(|s| {
                !s.is_empty() && s.chars().count() <= 80 && !s.chars().any(char::is_control)
            })
            .unwrap_or("이름 없는 작업 공간")
            .into();
        entry.editable = match state["access"].as_str() {
            Some("read") => Some(false),
            Some("edit") => Some(true),
            _ => None,
        };
        entry.identity = identity;
        entry.profile = profile;
        let id = entry.id.clone();
        self.active = Some(id.clone());
        self.entries.insert(0, entry);
        Ok(id)
    }

    pub fn select(&mut self, key: &str, sid: String) -> Result<()> {
        if Uuid::parse_str(&sid).is_err() {
            return Err("invalid_session");
        }
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.id == key)
            .ok_or("no_connection")?;
        if entry.identity.is_some() {
            entry.selected = Some(sid);
        }
        Ok(())
    }

    pub fn rename(&mut self, key: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.chars().count() > 60 || name.chars().any(char::is_control) {
            return Err("invalid_alias");
        }
        self.entries
            .iter_mut()
            .find(|e| e.id == key)
            .ok_or("no_connection")?
            .alias = (!name.is_empty()).then(|| name.to_owned());
        Ok(())
    }
    pub fn clear_active(&mut self) {
        self.active = None;
    }
    pub fn forget(&mut self, key: &str) {
        self.entries.retain(|e| e.id != key);
        if self.active.as_deref() == Some(key) {
            self.active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fixture(dir: &Path, name: &str) -> (Profile, Identity) {
        let root = dir.join(name);
        fs::create_dir(&root).unwrap();
        let path = root.join("config.json");
        write(&path,json!({"workspace":root,"claude_path":std::env::current_exe().unwrap(),"canary":"secret canary"}).to_string().as_bytes()).unwrap();
        let m = fs::metadata(root).unwrap();
        (
            Profile::new(path, false).unwrap(),
            Identity {
                scope: hash(name),
                tree: hash(format!("tree:{}:{}", m.dev(), m.ino())),
            },
        )
    }

    #[test]
    fn migrate_once_and_never_leak_private_references() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (profile, _) = fixture(dir, "a");
        // Match the actual three-field v0.1.1 schema, before launch reviews existed.
        let bytes = serde_json::to_vec(&json!({
            "path":profile.path, "attached":false, "fingerprint":profile.fingerprint
        }))
        .unwrap();
        write(&dir.join("connection.json"), &bytes).unwrap();
        let mut list = Registry::load(dir).unwrap();
        let e = list.get(None).unwrap();
        assert_eq!(e.profile.path, profile.path);
        assert_eq!(e.profile.fingerprint, profile.fingerprint);
        assert!(e.profile.review.is_none());
        assert!(e.selected.is_none());
        let key = e.id.clone();
        assert_eq!(
            fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let summaries = serde_json::to_string(&list.summaries()).unwrap();
        for value in ["config.json", "secret canary", &profile.fingerprint] {
            assert!(!summaries.contains(value));
        }
        list.forget(&key);
        list.save(dir).unwrap();
        assert!(Registry::load(dir).unwrap().summaries().is_empty());
        assert_eq!(fs::read(dir.join("connection.json")).unwrap(), bytes);
        profile.verify().unwrap();
    }

    #[test]
    fn same_labels_do_not_share_a_pin_or_alias() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (a, first) = fixture(dir, "a");
        let (b, second) = fixture(dir, "b");
        let mut list = Registry::load(dir).unwrap();
        let sid = Uuid::new_v4().to_string();
        let state = json!({"workspace":"demo","sessions":[{"id":sid} ]});
        let id = list
            .activate(a.clone(), Some(first.clone()), &state)
            .unwrap();
        list.rename(&id, "One").unwrap();
        list.select(&id, sid.clone()).unwrap();
        assert!(list.select(&id, "invalid".into()).is_err());
        list.activate(b.clone(), Some(second.clone()), &state)
            .unwrap();
        list.save(dir).unwrap();
        let mut list = Registry::load(dir).unwrap();
        assert!(list.get(None).unwrap().profile == b);
        assert!(list.for_folder(&dir.join("a")).unwrap().unwrap() == &a);
        assert_eq!(list.summaries()[1]["name"], "One");
        assert_eq!(list.pin(&a, Some(&first)), Some(sid.as_str()));
        assert_eq!(list.pin(&b, Some(&second)), None);
        assert_eq!(list.pin(&a, None), None);
        let changed = Identity {
            scope: hash("new owner"),
            ..first.clone()
        };
        assert_eq!(list.pin(&a, Some(&changed)), None);
        list.activate(a.clone(), Some(changed.clone()), &state)
            .unwrap();
        assert_eq!(list.pin(&a, Some(&changed)), None);
        assert_eq!(list.summaries()[0]["name"], "demo");
        list.select(&id, sid).unwrap();
        list.activate(a.clone(), Some(changed.clone()), &json!({"sessions":[]}))
            .unwrap();
        assert!(list.pin(&a, Some(&changed)).is_none());
    }

    #[test]
    fn unreadable_registry_is_not_silently_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE);
        write(&path, br#"{"version":42,"active":null,"entries":[]}"#).unwrap();
        assert!(Registry::load(tmp.path()).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            Registry::load(tmp.path()),
            Err("private_file_required")
        ));
    }
}
