//! Native desktop shell. Only the local bundled page can issue these IPC commands.
mod connection;
mod profile;
mod registry;

use connection::Connection;
use profile::private_file;
use registry::Registry;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex};
use tauri::{
    AppHandle, Manager, WebviewWindowBuilder,
    menu::{Menu, MenuItemBuilder, SubmenuBuilder},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, &'static str>;
struct Session {
    id: String,
    key: String,
    last_selection: u64,
    profile: profile::Profile,
    link: Connection,
}
#[derive(Default)]
struct Studio(Mutex<Option<Session>>);

fn data_dir(app: &AppHandle) -> Result<PathBuf> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "profile_unavailable")?;
    profile::ensure_dir(&dir)?;
    Ok(dir)
}

impl Session {
    fn info(&self, state: Value) -> Value {
        json!({"id":self.id,"key":self.key,"attached":self.profile.attached,"mcp":self.link.endpoint(),"initial":state})
    }
}

#[tauri::command]
fn workspaces(app: AppHandle) -> Result<Vec<Value>> {
    let studio = app.state::<Studio>();
    let _guard = studio.0.lock().map_err(|_| "offline")?;
    Ok(Registry::load(&data_dir(&app)?)?.summaries())
}

#[tauri::command]
fn edit_workspace(app: AppHandle, key: String, alias: Option<String>) -> Result<()> {
    let dir = data_dir(&app)?;
    let studio = app.state::<Studio>();
    let guard = studio.0.lock().map_err(|_| "offline")?;
    let mut list = Registry::load(&dir)?;
    if let Some(name) = alias {
        list.rename(&key, &name)?;
    } else {
        if guard.as_ref().is_some_and(|a| a.key == key) {
            return Err("workspace_connected");
        }
        list.forget(&key);
    }
    list.save(&dir)
}

#[tauri::command]
fn remember_selection(app: AppHandle, id: String, session_id: String, sequence: u64) -> Result<()> {
    let dir = data_dir(&app)?;
    let studio = app.state::<Studio>();
    let mut guard = studio.0.lock().map_err(|_| "offline")?;
    let session = guard
        .as_mut()
        .filter(|s| s.id == id)
        .ok_or("stale_connection")?;
    if sequence <= session.last_selection {
        return Ok(());
    }
    let mut list = Registry::load(&dir)?;
    list.select(&session.key, session_id)?;
    list.save(&dir)?;
    session.last_selection = sequence;
    Ok(())
}

#[tauri::command]
async fn connect(app: AppHandle, kind: String, key: Option<String>) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = data_dir(&app)?;
        let studio = app.state::<Studio>();
        let saved = Registry::load(&dir)?;
        let profile = match kind.as_str() {
            "resume" => saved.get(None)?.profile.clone(),
            "recent" => saved
                .get(Some(key.as_deref().ok_or("no_connection")?))?
                .profile
                .clone(),
            _ => profile::choose(&kind, &dir, &saved)?,
        };
        profile.verify()?;
        let mut guard = studio.0.lock().map_err(|_| "offline")?;
        let mut list = Registry::load(&dir)?;
        if let Some(session) = guard.as_mut()
            && session.profile == profile
            && let Ok(Some(identity)) = session.link.identity()
        {
            let selected = list.pin(&profile, Some(&identity));
            let state = session.link.call("state", json!({"session_id":selected}))?;
            if state["sessions"].is_array() {
                session.last_selection = 0;
                return Ok(session.info(state));
            }
        }
        let mut link = if profile.attached {
            Connection::attach(&profile.path)?
        } else {
            Connection::start(&connection::bundled_program()?, &profile.path)?
        };
        let identity = link.identity()?;
        let selected = list.pin(&profile, identity.as_ref());
        let state = link.call("state", json!({"session_id":selected,"revision":null}))?;
        let key = list.activate(profile.clone(), identity, &state)?;
        list.save(&dir)?;
        let connected = Session {
            id: Uuid::new_v4().to_string(),
            key,
            last_selection: 0,
            profile,
            link,
        };
        let info = connected.info(state);
        *guard = Some(connected);
        Ok(info)
    })
    .await
    .map_err(|_| "offline")?
}

#[tauri::command]
async fn operation(app: AppHandle, id: String, name: String, args: Value) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let studio = app.state::<Studio>();
        let mut guard = studio.0.lock().map_err(|_| "offline")?;
        let session = guard.as_mut().ok_or("no_connection")?;
        // A stale UI request must never reach a newly selected assignment.
        if session.id != id {
            return Err("profile_changed");
        }
        session.link.call(&name, args)
    })
    .await
    .map_err(|_| "offline")?
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    let mut items = SubmenuBuilder::new(app, "Workspace");
    for (id, title, shortcut) in [
        ("ade-new", "새 세션", "CmdOrCtrl+N"),
        ("ade-workspace", "작업 공간 연결…", "CmdOrCtrl+O"),
        ("ade-search", "세션 찾기", "CmdOrCtrl+K"),
        ("ade-review", "변경 내역 보기", "CmdOrCtrl+Shift+D"),
    ] {
        let item = MenuItemBuilder::with_id(id, title)
            .accelerator(shortcut)
            .build(app)?;
        items = items.item(&item);
    }
    menu.insert(&items.build()?, 1)?;
    Ok(menu)
}

fn main() {
    tauri::Builder::default()
        .manage(Studio::default())
        .invoke_handler(tauri::generate_handler![
            connect,
            operation,
            workspaces,
            edit_workspace,
            remember_selection
        ])
        .menu(menu)
        .on_menu_event(|app, event| {
            let Some(window) = app.get_webview_window("main") else {
                return;
            };
            let cmd = match event.id().as_ref() {
                "ade-new" => "new",
                "ade-workspace" => "workspace",
                "ade-search" => "search",
                "ade-review" => "review",
                _ => return,
            };
            let _ = window.show();
            let _ = window.set_focus();
            let _ = window.eval(format!("window.desktopAction?.('{cmd}')"));
        })
        .setup(|app| {
            WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .on_navigation(|url| url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("desktop startup failed")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event
                && let Ok(mut active) = app.state::<Studio>().0.lock()
            {
                active.take();
            }
        });
}
