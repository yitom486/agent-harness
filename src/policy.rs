//! Explicit per-workflow limits. Allowances are reservations, not billing estimates.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Allowance {
    pub total: u32,
    pub per_attempt: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkflowPolicy {
    pub max_steps: u32,
    pub max_dispatches: u32,
    pub max_attempts: u16,
    pub timeout_ms: u32,
    pub backoff_ms: u32,
    pub max_backoff_ms: u32,
    pub tokens: Option<Allowance>,
    pub cost_micros: Option<Allowance>,
}

impl WorkflowPolicy {
    pub fn validate(&self, steps: usize) -> Result<()> {
        if self.max_steps == 0
            || self.max_dispatches == 0
            || self.max_attempts == 0
            || self.timeout_ms == 0
            || self.backoff_ms == 0
            || self.max_backoff_ms < self.backoff_ms
        {
            return Err(Error::Invalid);
        }
        for limit in [self.tokens, self.cost_micros].into_iter().flatten() {
            if limit.per_attempt == 0 || limit.total < limit.per_attempt {
                return Err(Error::Invalid);
            }
        }
        if steps > self.max_steps as usize {
            return Err(Error::BudgetExhausted);
        }
        Ok(())
    }

    pub fn dispatch_limit(&self) -> u32 {
        [self.tokens, self.cost_micros]
            .into_iter()
            .flatten()
            .fold(self.max_dispatches, |n, a| {
                n.min(a.total.checked_div(a.per_attempt).unwrap_or(0))
            })
    }

    /// Attempts start at one. Cap both the shift and the result.
    pub fn retry_delay(&self, attempt: u32) -> Duration {
        let factor = 1u32
            .checked_shl(attempt.saturating_sub(1))
            .unwrap_or(u32::MAX);
        Duration::from_millis(
            self.backoff_ms
                .saturating_mul(factor)
                .min(self.max_backoff_ms)
                .into(),
        )
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowUsage {
    pub policy: Option<WorkflowPolicy>,
    pub dispatches: u64,
    pub steps: u64,
    pub reserved_tokens: Option<u64>,
    pub reserved_cost_micros: Option<u64>,
    pub trace_id: String,
    /// Earliest future backoff deadline among queued attempts, not a promise of readiness.
    pub next_retry_at_ms: Option<i64>,
}

/// Passed to the callback. Pass cancel to ACP or observe it in custom tools.
pub struct Attempt {
    pub number: u32,
    pub cancel: agentpools::CancellationToken,
    pub policy: Option<WorkflowPolicy>,
}
