//! Extract only mapped model labels and operator-authorized test excerpts.
use crate::{config::Config, evidence::Capture};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Observations {
    calls: BTreeMap<String, String>,
    ambiguous: bool,
}
impl Observations {
    pub fn observe(&mut self, cfg: &Config, frame: &Value, capture: &mut Capture) {
        // An init frame can echo an alias before the provider has replied.
        if frame["type"] == "assistant"
            && let Some(model) = frame["message"]["model"].as_str()
        {
            if !self.ambiguous
                && let Some(label) = cfg.public_models.get(model)
                && capture.model.observed.as_ref().is_none_or(|m| m == label)
                && capture.filter.safe(label)
            {
                capture.model.observed = Some(label.clone());
            } else {
                self.ambiguous = true;
                capture.model.observed = None;
            }
        }
        if capture.blocked || cfg.test_commands.is_empty() {
            return;
        }
        let Some(parts) = frame["message"]["content"].as_array() else {
            return;
        };
        for part in parts {
            if frame["type"] == "assistant"
                && part["type"] == "tool_use"
                && part["name"] == "Bash"
                && let (Some(id), Some(cmd)) =
                    (part["id"].as_str(), part["input"]["command"].as_str())
                && cfg.test_commands.iter().any(|item| item == cmd)
                && id.len() <= 128
                && self.calls.len() < 64
            {
                self.calls.insert(id.into(), cmd.into());
            }
            if frame["type"] == "user"
                && part["type"] == "tool_result"
                && let Some(id) = part["tool_use_id"].as_str()
                && let Some(cmd) = self.calls.remove(id)
                && let Some(text) = part["content"].as_str()
            {
                capture.test_excerpt(&cmd, text, part["is_error"].as_bool());
            }
        }
    }
}
