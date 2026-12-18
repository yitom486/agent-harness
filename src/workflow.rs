//! A workflow is a fixed, ordered plan owned by a trusted host. No implicit retries.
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
    /// The host has independently verified termination and absence of effects.
    RetryAfterNoEffect,
    /// Stop the workflow after reconciling this dispatched step.
    Abandon,
}
