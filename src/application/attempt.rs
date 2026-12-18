use super::Harness;
use crate::{
    Attempt, Error, Key, Result, StepAction, StepClaim, StepResult, ports::WorkflowStore, telemetry,
};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(super) struct Execution {
    result: Result<String>,
    timed_out: bool,
}

/// A deadline requests termination. Only the callback can confirm what actually happened.
pub(super) fn execute(
    claim: &StepClaim,
    callback: impl FnOnce(&Attempt) -> Result<String>,
) -> Execution {
    let attempt = Attempt {
        number: claim.attempt,
        policy: claim.policy,
        cancel: Default::default(),
    };
    let mut timed_out = false;
    let result = telemetry::operation("execute", || {
        let Some(policy) = claim.policy else {
            return callback(&attempt);
        };
        let limit = Duration::from_millis(policy.timeout_ms.into());
        let deadline = Instant::now() + limit;
        let token = attempt.cancel.clone();
        let result = thread::scope(|scope| {
            let (stop, rx) = mpsc::channel::<()>();
            thread::Builder::new()
                .spawn_scoped(scope, move || {
                    let wait = deadline.saturating_duration_since(Instant::now());
                    if matches!(rx.recv_timeout(wait), Err(mpsc::RecvTimeoutError::Timeout)) {
                        token.cancel();
                    }
                })
                .map_err(|_| Error::RetryableNoEffect)?;
            let result = if Instant::now() >= deadline {
                Err(Error::RetryableNoEffect)
            } else {
                callback(&attempt)
            };
            timed_out = Instant::now() >= deadline;
            drop(stop);
            result
        });
        if timed_out {
            tracing::warn!(target:"agent_harness::workflow",outcome="timeout",timeout_ms=policy.timeout_ms);
        }
        result
    });
    Execution { result, timed_out }
}

impl<S: WorkflowStore> Harness<S> {
    pub(super) fn settle(
        &mut self,
        key: &Key,
        run: &str,
        claim: StepClaim,
        execution: Execution,
    ) -> Result<StepResult> {
        let Execution { result, timed_out } = execution;
        match result {
            Ok(output) => {
                // Preserve even a late confirmed success so it is never replayed as work.
                self.update_step(
                    key,
                    run,
                    &claim.ticket,
                    StepAction::Complete {
                        output: output.clone(),
                    },
                )?;
                if timed_out {
                    return Err(Error::Timeout);
                }
                Ok(StepResult {
                    id: claim.step.id,
                    output,
                })
            }
            Err(e) => {
                if matches!(e, Error::RetryableNoEffect) {
                    self.update_step(key, run, &claim.ticket, StepAction::RetryAfterNoEffect)?;
                }
                Err(if timed_out { Error::Timeout } else { e })
            }
        }
    }
}
