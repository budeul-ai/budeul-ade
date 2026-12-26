//! Only a single live, native file selection can be confirmed. The renderer
//! receives a display summary and a one-use ID, never paths, files or tokens.
use crate::Result;
use serde_json::{Value, json};
use std::sync::{Mutex, mpsc};
use std::time::Duration;
use uuid::Uuid;

struct Pending {
    id: String,
    reply: mpsc::Sender<String>,
}

#[derive(Default)]
pub struct Approvals(Mutex<Option<Pending>>);

impl Approvals {
    pub fn request(&self, prompt: Value, show: impl FnOnce(Value) -> Result<()>) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let (reply, rx) = mpsc::channel();
        {
            let mut pending = self.0.lock().map_err(|_| "dismissed")?;
            if pending.is_some() {
                return Err("connection_busy");
            }
            *pending = Some(Pending {
                id: id.clone(),
                reply,
            });
        }
        let response = show(json!({"id":id,"prompt":prompt})).and_then(|()| {
            rx.recv_timeout(Duration::from_secs(180))
                .map_err(|_| "dismissed")
        });
        // Discard unconsumed IDs after a failed send or a renderer timeout.
        let mut slot = self.0.lock().map_err(|_| "dismissed")?;
        if slot.as_ref().is_some_and(|p| p.id == id) {
            slot.take();
        }
        response
    }

    pub fn answer(&self, id: &str, choice: String) -> Result<()> {
        let pending = self
            .0
            .lock()
            .map_err(|_| "dismissed")?
            .take_if(|p| p.id == id)
            .ok_or("dismissed")?;
        pending.reply.send(choice).map_err(|_| "dismissed")
    }

    pub fn cancel(&self) {
        if let Ok(mut slot) = self.0.lock() {
            slot.take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approvals_are_single_use_and_bound_to_the_open_dialog() {
        let approvals = Approvals::default();
        let mut id = String::new();
        let result = approvals.request(json!({}), |value| {
            id = value["id"].as_str().unwrap().into();
            assert_eq!(
                approvals.answer("other", "confirm".into()),
                Err("dismissed")
            );
            assert_eq!(
                approvals.request(json!({}), |_| Ok(())),
                Err("connection_busy")
            );
            approvals.answer(&id, "cancel".into())
        });
        assert_eq!(result.unwrap(), "cancel");
        assert_eq!(approvals.answer(&id, "confirm".into()), Err("dismissed"));
        assert_eq!(
            approvals.request(json!({}), |_| {
                approvals.cancel();
                Ok(())
            }),
            Err("dismissed")
        );
        assert_eq!(
            approvals.request(json!({}), |_| Err("dismissed")),
            Err("dismissed")
        );
    }
}
