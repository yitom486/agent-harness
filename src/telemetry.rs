//! No global subscriber or exporter. Hosts decide how to collect events.
#[cfg(feature = "acp")]
pub(crate) fn observe<T>(
    operation: &'static str,
    shared: bool,
    execute: impl FnOnce() -> std::result::Result<(T, &'static str), crate::acp::AcpError>,
) -> std::result::Result<T, crate::acp::AcpError> {
    use crate::acp::AcpError;
    let span = tracing::info_span!(target: "agent_harness::acp", "acp.turn", operation, shared);
    let _entered = span.enter();
    let started = std::time::Instant::now();
    let result = execute();
    let outcome = match &result {
        Ok((_, label)) => *label,
        Err(AcpError::Cancelled | AcpError::Ledger(crate::Error::Cancelled)) => "cancelled",
        Err(AcpError::Ledger(crate::Error::Pending)) => "pending",
        Err(AcpError::Ledger(_)) => "ledger_error",
        Err(AcpError::Engine(_)) => "engine_error",
        Err(AcpError::Incomplete(_)) => "incomplete",
        Err(AcpError::SingleSession) => "unsupported",
    };
    tracing::info!(target: "agent_harness::acp",
        operation, shared, outcome,
        elapsed_ms = started.elapsed().as_millis() as u64
    );
    result.map(|(value, _)| value)
}

use crate::{Error, Result, StepClaim};
use std::time::Instant;

pub(crate) fn operation<T>(op: &'static str, execute: impl FnOnce() -> Result<T>) -> Result<T> {
    let span = tracing::info_span!(target: "agent_harness::workflow", "workflow.operation",
        op, trace_id = tracing::field::Empty, retry_ms = tracing::field::Empty
    );
    let _guard = span.enter();
    let started = Instant::now();
    let result = execute();
    let outcome = match &result {
        Ok(_) => "ok",
        Err(Error::BudgetExhausted) => "budget_exhausted",
        Err(Error::Timeout) => "timeout",
        Err(Error::Pending) => "pending",
        Err(Error::RetryDeferred { .. }) => "deferred",
        Err(Error::RetryableNoEffect) => "retryable_no_effect",
        Err(Error::Stale) => "stale",
        Err(Error::Cancelled) => "cancelled",
        Err(Error::Abandoned) => "abandoned",
        Err(_) => "error",
    };
    tracing::info!(target: "agent_harness::workflow",
        op, outcome, elapsed_ms = started.elapsed().as_millis() as u64
    );
    result
}

pub(crate) fn attempt(claim: &StepClaim) -> tracing::Span {
    tracing::info_span!(target: "agent_harness::workflow", "workflow.attempt",
        trace_id = %claim.trace_id, position = claim.position, attempt = claim.attempt
    )
}
