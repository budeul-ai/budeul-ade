//! Native, window-owned sheets. The blocking IPC worker waits for the answer,
//! while AppKit's main thread is free to dismiss the sheet or close the app.
use crate::{Result, approval::Approvals};
use rfd::AsyncFileDialog;
use serde_json::{Value, json};
use std::{future::Future, path::PathBuf, sync::mpsc};
use tauri::{Manager, WebviewWindow, ipc::Channel};

pub struct Dialogs(pub WebviewWindow, pub Channel<Value>);

impl Dialogs {
    fn sheet<T, F>(&self, open: impl FnOnce(&WebviewWindow) -> F + Send + 'static) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (send, reply) = mpsc::sync_channel(1);
        let owner = self.0.clone();
        self.0
            .run_on_main_thread(move || {
                // A missing owner must never fall back to a free-floating system notification.
                if !owner.is_visible().unwrap_or(false) {
                    return;
                }
                let response = open(&owner);
                tauri::async_runtime::spawn(async move {
                    let _ = send.send(response.await);
                });
            })
            .map_err(|_| "dismissed")?;
        let result = reply.recv().map_err(|_| "dismissed")?;
        if !self.0.is_visible().unwrap_or(false) {
            return Err("dismissed");
        }
        Ok(result)
    }

    pub fn file(&self, title: &'static str, extension: Option<&'static str>) -> Result<PathBuf> {
        self.sheet(move |owner| {
            let mut picker = AsyncFileDialog::new().set_parent(owner).set_title(title);
            if let Some(ext) = extension {
                picker = picker.add_filter("budeul ADE", &[ext]);
            }
            picker.pick_file()
        })?
        .map(|f| f.path().to_owned())
        .ok_or("dismissed")
    }

    pub fn folder(&self) -> Result<PathBuf> {
        self.sheet(|owner| {
            AsyncFileDialog::new()
                .set_parent(owner)
                .set_title("Choose a trusted project folder")
                .pick_folder()
        })?
        .map(|f| f.path().to_owned())
        .ok_or("dismissed")
    }
    fn ask(&self, prompt: Value) -> Result<String> {
        let answer = self
            .0
            .state::<Approvals>()
            .request(prompt, |msg| self.1.send(msg).map_err(|_| "dismissed"))?;
        if !self.0.is_visible().unwrap_or(false) {
            return Err("dismissed");
        }
        Ok(answer)
    }

    pub fn confirm(&self, title: &str, details: String, action: &str) -> Result<()> {
        let answer = self.ask(json!({"title":title,"details":details,"action":action}))?;
        if answer == "confirm" {
            Ok(())
        } else {
            Err("dismissed")
        }
    }

    pub fn login(&self, description: String) -> Result<bool> {
        let answer = self.ask(
            json!({"title":"Claude Code authentication","details":description,
            "chooseLogin":true,"action":"Use Claude Code login"}),
        )?;
        match answer.as_str() {
            "confirm" => Ok(true),
            "file" => Ok(false),
            _ => Err("dismissed"),
        }
    }

    pub fn access(&self, description: String) -> Result<&'static str> {
        let answer = self.ask(
            json!({"title":"Claude Code 접근 권한","details":description,"chooseAccess":true}),
        )?;
        match answer.as_str() {
            "read" => Ok("read"),
            "edit" => Ok("edit"),
            _ => Err("dismissed"),
        }
    }
}
