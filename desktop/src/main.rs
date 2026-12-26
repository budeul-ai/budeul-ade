//! Native desktop shell. Only the local bundled page can issue these IPC commands.
mod connection;
mod profile;

use connection::Connection;
use profile::{Profile, private_file};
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
    profile: Profile,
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
    fn info(&self) -> Value {
        json!({"id":self.id,"attached":self.profile.attached,"mcp":self.link.endpoint()})
    }
}

#[tauri::command]
async fn connect(app: AppHandle, kind: String) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = data_dir(&app)?;
        let studio = app.state::<Studio>();
        let profile = if kind == "resume" {
            Profile::load(&dir)?
        } else {
            profile::choose(&kind, &dir)?
        };
        let mut guard = studio.0.lock().map_err(|_| "offline")?;
        if let Some(session) = guard.as_mut()
            && session.profile == profile
            && session.link.call("state", json!({})).is_ok()
        {
            return Ok(session.info());
        }
        let mut link = if profile.attached {
            Connection::attach(&profile.path)?
        } else {
            Connection::start(&connection::bundled_program()?, &profile.path)?
        };
        // Do not replace the last good workspace until the new one is responsive.
        let state = link.call("state", json!({}))?;
        if !state["sessions"].is_array() {
            return Err("invalid_connection");
        }
        if kind != "resume" {
            profile.save(&dir)?;
        }
        let connected = Session {
            id: Uuid::new_v4().to_string(),
            profile,
            link,
        };
        let info = connected.info();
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
        .invoke_handler(tauri::generate_handler![connect, operation])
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
