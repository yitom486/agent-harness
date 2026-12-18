//! The trusted host can submit an ordered plan or a dependency graph.
use crate::{State, Ticket};
use serde::{Deserialize, Serialize};

/// Include the operation version and immutable input references in the plan.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub input: String,
}

#[derive(Debug, Serialize)]
pub struct Checkpoint {
    pub id: String,
    pub state: State,
}

#[derive(Debug, Serialize)]
pub struct StepResult {
    pub id: String,
    pub output: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepClaim {
    pub step: Step,
    pub attempt: u32,
    pub position: i64,
    pub policy: Option<crate::WorkflowPolicy>,
    pub trace_id: String,
    /// Stable across attempts. Pass to external services as the idempotency key.
    pub effect_id: String,
    /// Private to this attempt. Never pass to external services.
    pub ticket: Ticket,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingStep {
    pub id: String,
    pub effect_id: String,
    pub ticket: Ticket,
    pub dispatched: bool,
}

#[derive(Debug, Serialize)]
pub struct UnfinishedWorkflow {
    pub name: String,
    pub run: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum StepAction {
    /// Commit before invoking external code.
    Dispatch,
    /// Only for an unstarted claim.
    Release,
    Complete {
        output: String,
    },
    /// Atomically checkpoint this task and attach a child graph before all successors.
    Expand {
        output: String,
        tasks: Vec<Task>,
    },
    /// The host has independently verified termination and absence of effects.
    RetryAfterNoEffect,
    /// Stop the workflow after reconciling this dispatched step.
    Abandon,
}

/// Dependencies must name other tasks in the same submitted batch.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub input: String,
    pub depends_on: Vec<String>,
}

/// Evidence supplied by the trusted host after checking the original worker and service.
pub enum Evidence {
    Unknown,
    Completed(String),
    Expanded { output: String, tasks: Vec<Task> },
    StoppedWithoutEffect,
}
