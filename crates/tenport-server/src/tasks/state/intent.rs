use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::TaskState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Intent {
    pub goal: String,
    pub behaviours: Vec<String>,
    pub new_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Proof {
    pub behaviour: String,
    pub file: String,
    pub test: String,
    pub failure: String,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct Text {
    text: String,
}

impl TaskState {
    pub(super) fn write_intent(&mut self, intent: Intent) {
        self.intent = Some(intent);
    }

    pub(super) fn make_decision(&mut self, decision: Text) {
        self.decisions.push(decision.text);
    }

    pub(super) fn add_note(&mut self, note: Text) {
        self.last_note = Some(note.text);
    }

    pub(super) fn record_proof(&mut self, proof: Proof) {
        self.proofs.push(proof);
    }

    pub fn unproved_behaviours(&self) -> Vec<String> {
        let Some(intent) = &self.intent else {
            return Vec::new();
        };
        intent
            .behaviours
            .iter()
            .filter(|behaviour| !self.is_proved(behaviour))
            .cloned()
            .collect()
    }

    fn is_proved(&self, behaviour: &str) -> bool {
        self.proofs.iter().any(|proof| proof.behaviour == behaviour)
    }
}
