use serde::Serialize;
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
}

impl LastCheck {
    pub(in crate::tasks) fn of(finished: &CheckFinished) -> Option<Self> {
        Some(Self {
            sha: finished.sha.clone()?,
            tier: finished.tier?,
            ok: finished.ok?,
            summary: finished.summary.clone()?,
            output: finished.output.clone(),
        })
    }

    fn is_green_fast_at(&self, head: &CommitSha) -> bool {
        self.tier == CheckTier::Fast && self.ok && self.sha == *head
    }
}

impl TaskState {
    pub(super) fn finish_check(&mut self, finished: &CheckFinished) {
        let Some(check) = LastCheck::of(finished) else {
            return;
        };
        match check.tier {
            CheckTier::Fast => self.last_fast_check = Some(check.clone()),
            CheckTier::Full => {
                self.last_full_check = Some(check.clone());
                self.since_gate.full_check_since_gate = Some(check.clone());
            }
        }
        self.last_check = Some(check);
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
