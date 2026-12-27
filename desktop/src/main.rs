//! Native desktop shell. Only the local bundled page can issue these IPC commands.
mod approval;
#[path = "../../src/channels.rs"]
mod channels;
mod connection;
#[path = "../../src/desktop_approval.rs"]
mod desktop_approval;
mod dialogs;
mod profile;
mod registry;
mod review;
mod studio;

use serde_json::Value;
use std::path::PathBuf;
use studio::Studio;
use tauri::{
    AppHandle, Manager, WebviewWindowBuilder,
    menu::{Menu, MenuItemBuilder, SubmenuBuilder},
};

type Result<T> = std::result::Result<T, &'static str>;
fn data_dir(app: &AppHandle) -> Result<PathBuf> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "profile_unavailable")?;
    profile::ensure_dir(&dir)?;
    Ok(dir)
}

#[tauri::command]
fn workspaces(app: AppHandle) -> Result<Vec<Value>> {
    app.state::<Studio>().list(&data_dir(&app)?)
}

#[tauri::command]
async fn pending_reviews(app: AppHandle, id: String) -> Result<Vec<Value>> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Studio>().pending_reviews(&data_dir(&app)?, &id)
    })
    .await
    .map_err(|_| "offline")?
}

#[tauri::command]
fn edit_workspace(app: AppHandle, key: String, alias: Option<String>) -> Result<()> {
    app.state::<Studio>()
        .edit(&data_dir(&app)?, &key, alias.as_deref())
}

#[tauri::command]
fn remember_selection(app: AppHandle, id: String, session_id: String, sequence: u64) -> Result<()> {
    app.state::<Studio>()
        .remember(&data_dir(&app)?, &id, session_id, sequence)
}

#[tauri::command]
async fn disconnect(app: AppHandle, key: String, instance: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Studio>()
            .disconnect(&data_dir(&app)?, &key, &instance)
    })
    .await
    .map_err(|_| "offline")?
}

#[tauri::command]
async fn pick_session_folder(
    app: AppHandle,
    window: tauri::WebviewWindow,
    approval: tauri::ipc::Channel<Value>,
    id: String,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = data_dir(&app)?;
        let dialogs = dialogs::Dialogs(window, approval);
        let folder = dialogs.folder()?;
        app.state::<Studio>()
            .stage_folder(&dir, &id, &folder, Some(&dialogs))
    })
    .await
    .map_err(|_| "offline")?
}

#[tauri::command]
fn discard_session_folder(app: AppHandle, key: String) {
    let _ = app.state::<Studio>().take_folder(&key);
}

#[tauri::command]
async fn connect(
    app: AppHandle,
    window: tauri::WebviewWindow,
    approval: tauri::ipc::Channel<Value>,
    kind: String,
    key: Option<String>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = data_dir(&app)?;
        let dialogs = dialogs::Dialogs(window, approval);
        let reauthorize = |reason| {
            // Bookmarks and startup cannot silently adopt a new controller.
            if !matches!(kind.as_str(), "attach" | "local") || reason == "unverified_workspace" {
                return Err(reason);
            }
            dialogs.confirm(
                "새 작업 공간으로 연결할까요?",
                "기존 할당 또는 제어 권한과 다릅니다. 이전 선택과 임시 입력을 가져오지 않습니다."
                    .into(),
                "새로 연결",
            )
        };
        let studio = app.state::<Studio>();
        studio.connect_checked(
            &dir,
            &connection::bundled_program()?,
            |saved| {
                if kind == "session-folder" {
                    let picked = studio.take_folder(key.as_deref().ok_or("invalid_selection")?)?;
                    let profile = profile::new_project(
                        &dialogs,
                        &dir,
                        saved,
                        picked.path()?,
                        picked.setup.as_ref(),
                    )?;
                    picked.path()?;
                    Ok(profile)
                } else {
                    profile::choose(&dialogs, &kind, key.as_deref(), &dir, saved)
                }
            },
            reauthorize,
        )
    })
    .await
    .map_err(|_| "offline")?
}

#[tauri::command]
async fn operation(app: AppHandle, id: String, name: String, args: Value) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || app.state::<Studio>().operation(&id, &name, args))
        .await
        .map_err(|_| "offline")?
}

#[tauri::command]
fn answer_approval(window: tauri::WebviewWindow, id: String, choice: String) -> Result<()> {
    if window.label() != "main" {
        return Err("dismissed");
    }
    window.state::<approval::Approvals>().answer(&id, choice)
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    let mut items = SubmenuBuilder::new(app, "Workspace");
    for (id, title, shortcut) in [
        ("ade-new", "New Session", "CmdOrCtrl+N"),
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
        .manage(approval::Approvals::default())
        .invoke_handler(tauri::generate_handler![
            connect,
            pick_session_folder,
            discard_session_folder,
            answer_approval,
            disconnect,
            operation,
            pending_reviews,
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
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed
            ) {
                window.state::<approval::Approvals>().cancel();
            }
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
            if let tauri::RunEvent::Exit = event {
                app.state::<approval::Approvals>().cancel();
                app.state::<Studio>().shutdown();
            }
        });
}
