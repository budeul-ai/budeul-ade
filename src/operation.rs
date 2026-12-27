//! Private launch and completion data shared across the execution boundary.
//! A prompt may travel on the supervisor pipe but never in public receipts.
use crate::{
    config::{Config, Grant},
    launcher::Launcher,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct Job {
    pub(crate) cfg: Config,
    pub(crate) launcher: Launcher,
    pub(crate) grant: Grant,
    pub(crate) id: String,
    pub prompt: String,
}

pub struct PendingTurn {
    pub id: String,
    pub prompt: String,
}

pub struct Outcome {
    pub status: &'static str,
    pub error: Option<&'static str>,
    pub answer: Option<String>,
    pub claude_id: Option<String>,
    pub exit_code: Option<i32>,
    pub cost_usd: Option<f64>,
}

impl Outcome {
    pub fn success() -> Self {
        Self {
            status: "succeeded",
            error: None,
            answer: None,
            claude_id: None,
            exit_code: None,
            cost_usd: None,
        }
    }
    pub fn error(status: &'static str, error: &'static str) -> Self {
        Self {
            status,
            error: Some(error),
            ..Self::success()
        }
    }
}
