use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::{TaskState, WorktreeHead};
use crate::tasks::model::{CheckFinished, CheckTier, CommitSha};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LastCheck {
    #[schema(value_type = String)]
    pub sha: CommitSha,
    pub tier: CheckTier,
    pub ok: bool,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(skip)]
    pub at: OffsetDateTime,
}

impl LastCheck {
    pub(in crate::tasks) fn of(finished: &CheckFinished, at: OffsetDateTime) -> Option<Self> {
        Some(Self {
            sha: finished.sha.clone()?,
            tier: finished.tier?,
            ok: finished.ok?,
            summary: finished.summary.clone()?,
            output: finished.output.clone(),
            at,
        })
    }

    fn is_made_before(&self, other: Option<&Self>) -> bool {
        other.is_some_and(|other| self.at < other.at)
    }

    fn is_green_fast_at(&self, head: &CommitSha) -> bool {
        self.tier == CheckTier::Fast && self.ok && self.sha == *head
    }
}

impl TaskState {
    pub(super) fn finish_check(&mut self, finished: &CheckFinished, at: OffsetDateTime) {
        let Some(check) = LastCheck::of(finished, at) else {
            return;
        };
        if !check.is_made_before(self.last_check_of(check.tier)) {
            self.keep_last_check_of_its_tier(check.clone());
        }
        if !check.is_made_before(self.last_check.as_ref()) {
            self.last_check = Some(check);
        }
    }

    fn last_check_of(&self, tier: CheckTier) -> Option<&LastCheck> {
        match tier {
            CheckTier::Fast => self.last_fast_check.as_ref(),
            CheckTier::Full => self.last_full_check.as_ref(),
        }
    }

    fn keep_last_check_of_its_tier(&mut self, check: LastCheck) {
        match check.tier {
            CheckTier::Fast => self.last_fast_check = Some(check),
            CheckTier::Full => {
                self.last_full_check = Some(check.clone());
                self.since_gate.full_check_since_gate = Some(check);
            }
        }
    }

    pub(super) fn has_green_fast_check_at(&self, head: &CommitSha) -> bool {
        self.last_fast_check
            .as_ref()
            .is_some_and(|check| check.is_green_fast_at(head))
    }

    pub fn failed_full_check(&self, worktree: Option<&WorktreeHead>) -> Option<&LastCheck> {
        let full = self.since_gate.full_check_since_gate.as_ref()?;
        let red_at_gate = !full.ok && Some(&full.sha) == self.gates.last();
        (red_at_gate && self.is_at_gate(worktree)).then_some(full)
    }
}
