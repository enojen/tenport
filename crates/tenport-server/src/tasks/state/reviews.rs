use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::TaskState;
use crate::tasks::model::CommitSha;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Review {
    pub items: Vec<ReviewItem>,
    pub new_words: Vec<NewWord>,
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub sha: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReviewItem {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewWord {
    pub word: String,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Finding {
    pub title: String,
    pub why: String,
    pub what: String,
    pub done: String,
}

impl Review {
    fn has_report(&self) -> bool {
        self.text.is_none()
    }
}

impl TaskState {
    pub(super) fn finish_review(&mut self, review: Review) {
        self.keep_review(review);
        self.since_gate.review_since_gate = true;
    }

    fn keep_review(&mut self, review: Review) {
        let kept = review.agent.as_ref().and_then(|agent| {
            self.reviews
                .iter()
                .position(|kept| kept.agent.as_ref() == Some(agent))
        });
        let Some(index) = kept else {
            self.reviews.push(review);
            return;
        };
        if self.reviews[index].has_report() && !review.has_report() {
            return;
        }
        self.reviews[index] = review;
    }

    pub(super) fn has_review_for(&self, head: &CommitSha) -> bool {
        self.since_gate.review_since_gate
            || self
                .reviews
                .iter()
                .any(|review| review.sha.as_ref() == Some(head))
    }
}
