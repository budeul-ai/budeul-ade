//! Private launch and completion data shared across the execution boundary.
//! A prompt may travel on the supervisor pipe but never in public receipts.
use crate::{
    config::{Config, Grant},
    evidence::Capture,
    launcher::Launcher,
    store::Store,
};
use serde::{Deserialize, Serialize};
use std::{process::ExitStatus, time::Duration};

#[derive(Serialize, Deserialize)]
pub(crate) struct Job {
    pub(crate) cfg: Config,
    pub(crate) launcher: Launcher,
    pub(crate) discovery_revision: Option<String>,
    pub(crate) grant: Grant,
    pub(crate) id: String,
    pub prompt: String,
}

/// The previous verified conversation and its public selection, captured
/// while claiming the turn. No provider model identifier crosses this boundary.
pub struct Conversation {
    pub session: String,
    pub resume: Option<String>,
    pub previous_model_selected: bool,
}

/// Persisted as mutually exclusive check / command rows. A historical turn
/// without either marker is a coding turn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Coding,
    Check,
    Command,
}

pub struct PendingTurn {
    pub id: String,
    pub prompt: String,
}

pub struct Outcome {
    pub status: &'static str,
    pub error: Option<crate::Error>,
    pub answer: Option<String>,
    pub provider_session_id: Option<String>,
    pub exit_code: Option<i32>,
    pub cost_usd: Option<f64>,
}

impl Outcome {
    pub fn success() -> Self {
        Self {
            status: "succeeded",
            error: None,
            answer: None,
            provider_session_id: None,
            exit_code: None,
            cost_usd: None,
        }
    }
    pub fn error(status: &'static str, error: crate::Error) -> Self {
        Self {
            status,
            error: Some(error),
            ..Self::success()
        }
    }
}

/// One bounded observation from a supervised process. Only the adapter sees
/// provider frames, tool inputs, permission channels or raw check output.
pub(crate) enum ProcessEvent {
    Idle,
    Consumed,
    Progress(&'static str, String),
    Closed,
    Failed(crate::Error),
}

/// An adapter interprets I/O. The supervisor alone owns the process group,
/// wall-clock deadline, cancellation and terminal commit. A poll error means
/// the outcome is uncertain. A confirmed check failure is an explicit event.
pub(crate) trait ProcessIo {
    fn service(&mut self, _job: &Job, _db: &Store) -> crate::Result<()> {
        Ok(())
    }
    fn poll(
        &mut self,
        job: &Job,
        db: &Store,
        capture: &mut Capture,
        wait: Duration,
    ) -> crate::Result<ProcessEvent>;
    fn finish(self, status: ExitStatus, capture: &mut Capture) -> Outcome;
}
