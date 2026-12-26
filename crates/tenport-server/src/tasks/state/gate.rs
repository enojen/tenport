use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{SinceGate, TaskState, WorktreeHead};
use crate::tasks::model::CommitSha;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GateGap {
    Intent,
    Proof,
    CleanWorktree,
    FastCheck,
    Review,
    Try,
    Note,
}

impl GateGap {
    pub fn is_warning(self) -> bool {
        matches!(self, Self::Intent | Self::Note)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Proof => "proof",
            Self::CleanWorktree => "clean-worktree",
            Self::FastCheck => "fast-check",
            Self::Review => "review",
            Self::Try => "try",
            Self::Note => "note",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum NextStep {
    #[serde(rename = "worker")]
    Worker,
    #[serde(rename = "check")]
    Check,
    #[serde(rename = "try")]
    Try,
    #[serde(rename = "pr-worker")]
    PrWorker,
    #[serde(rename = "none")]
    None,
}

impl NextStep {
    pub fn name(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Check => "check",
            Self::Try => "try",
            Self::PrWorker => "pr-worker",
            Self::None => "none",
        }
    }

    pub fn is_worker_agent(self) -> bool {
        matches!(self, Self::Worker | Self::PrWorker)
    }
}

impl TaskState {
    pub(super) fn pass_gate(&mut self, sha: Option<&CommitSha>) {
        if let Some(sha) = sha {
            self.gates.push(sha.clone());
            self.since_gate = SinceGate::default();
        }
    }

    pub fn gate_gaps(&self, worktree: &WorktreeHead) -> Vec<GateGap> {
        self.gaps_at(Some(worktree))
    }

    pub fn gaps_at(&self, worktree: Option<&WorktreeHead>) -> Vec<GateGap> {
        let at_head = |judge: fn(&Self, &CommitSha) -> bool| {
            worktree.is_some_and(|worktree| judge(self, &worktree.head))
        };
        let open = [
            (GateGap::Intent, self.intent.is_none()),
            (GateGap::Proof, !self.unproved_behaviours().is_empty()),
            (
                GateGap::CleanWorktree,
                worktree.is_some_and(|worktree| !worktree.clean),
            ),
            (GateGap::FastCheck, !at_head(Self::has_green_fast_check_at)),
            (GateGap::Review, !at_head(Self::has_review_for)),
            (GateGap::Try, self.try_record.is_none()),
            (GateGap::Note, self.last_note.is_none()),
        ];
        open.into_iter()
            .filter(|(_, missing)| *missing)
            .map(|(gap, _)| gap)
            .collect()
    }

    pub fn next_step(&self, full_checks: bool) -> NextStep {
        if self.open_card().is_some() {
            return NextStep::None;
        }
        let Some(gate) = self.gates.last() else {
            return NextStep::Worker;
        };
        if self.since_gate.pull_request_since_gate {
            return NextStep::None;
        }
        if !full_checks {
            return self.try_step(gate);
        }
        self.full_check_step(gate)
    }

    fn full_check_step(&self, gate: &CommitSha) -> NextStep {
        let at_gate = self
            .last_full_check
            .as_ref()
            .filter(|full| full.sha == *gate);
        let Some(full) = at_gate else {
            return NextStep::Check;
        };
        if !full.ok {
            return self.step_after_red_full_check();
        }
        self.try_step(gate)
    }

    fn try_step(&self, gate: &CommitSha) -> NextStep {
        if self.try_failure_at_gate().is_some() {
            return NextStep::Worker;
        }
        if self.needs_try(gate) {
            NextStep::Try
        } else {
            NextStep::PrWorker
        }
    }

    fn step_after_red_full_check(&self) -> NextStep {
        if self.since_gate.full_check_since_gate.is_none() {
            NextStep::Check
        } else {
            NextStep::Worker
        }
    }

    pub fn step_sha(&self, step: NextStep) -> Option<&CommitSha> {
        let works_on_gate = matches!(step, NextStep::Check | NextStep::Try | NextStep::PrWorker);
        self.gates.last().filter(|_| works_on_gate)
    }

    pub(super) fn is_at_gate(&self, worktree: Option<&WorktreeHead>) -> bool {
        worktree.is_some_and(|worktree| worktree.clean && self.gates.last() == Some(&worktree.head))
    }
}
