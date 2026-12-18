//! Bounded waves of host callbacks. Workers never own a database transaction.
use super::Harness;
use crate::{
    Error, Evidence, Key, PendingStep, Result, Step, StepAction, StepClaim, StepResult,
    ports::WorkflowStore,
};
use std::{sync::mpsc, thread};

impl<S: WorkflowStore> Harness<S> {
    /// Execute one wave with at most `workers` scoped threads. The store also
    /// enforces the workflow-wide limit across hosts. An empty vector means done.
    /// On error, all started callbacks are drained and successful siblings saved.
    pub fn run_ready(
        &mut self,
        key: &Key,
        run: &str,
        workers: u16,
        execute: impl Fn(&Step, &str) -> Result<String> + Sync,
    ) -> Result<Vec<StepResult>> {
        if workers == 0 {
            return Err(Error::Invalid);
        }
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let mut failure = None;
            let execute = &execute;
            for n in 0..workers {
                let StepClaim {
                    step,
                    ticket,
                    effect_id,
                } = match self.claim_step(key, run) {
                    Ok(Some(claim)) => claim,
                    Ok(None) => break,
                    Err(Error::Pending) if n > 0 => break,
                    Err(err) => {
                        failure = Some(err);
                        break;
                    }
                };
                if let Err(err) = self.update_step(key, run, &ticket, StepAction::Dispatch) {
                    failure = Some(err);
                    break;
                }
                let sender = tx.clone();
                let active = ticket.clone();
                let spawned = thread::Builder::new().spawn_scoped(scope, move || {
                    let result = execute(&step, &effect_id);
                    let _ = sender.send((active, step.id, result));
                });
                if let Err(err) = spawned {
                    // The callback never started, so this attempt provably had no effect.
                    let reset = self.update_step(key, run, &ticket, StepAction::RetryAfterNoEffect);
                    failure = Some(reset.err().unwrap_or_else(|| Error::Backend(Box::new(err))));
                    break;
                }
            }
            drop(tx);
            let mut completed = Vec::new();
            for (ticket, id, result) in rx {
                match result.and_then(|output| {
                    self.update_step(
                        key,
                        run,
                        &ticket,
                        StepAction::Complete {
                            output: output.clone(),
                        },
                    )?;
                    Ok(StepResult { id, output })
                }) {
                    Ok(done) => completed.push(done),
                    Err(err) => {
                        failure.get_or_insert(err);
                    }
                }
            }
            failure.map_or(Ok(completed), Err)
        })
    }

    /// Probe each attempt once, outside transactions. The host must establish
    /// termination and check the external receipt before declaring no effect.
    /// A requeued step is eligible for a later wave, never retried in this call.
    pub fn reconcile_steps(
        &mut self,
        key: &Key,
        run: &str,
        mut probe: impl FnMut(&PendingStep) -> Result<Evidence>,
    ) -> Result<usize> {
        let mut count = 0;
        for pending in self.pending_steps(key, run)? {
            let action = match probe(&pending)? {
                Evidence::Unknown => continue,
                Evidence::Expanded { output, tasks } => StepAction::Expand { output, tasks },
                Evidence::Completed(output) => StepAction::Complete { output },
                Evidence::StoppedWithoutEffect if pending.dispatched => {
                    StepAction::RetryAfterNoEffect
                }
                Evidence::StoppedWithoutEffect => StepAction::Release,
            };
            self.update_step(key, run, &pending.ticket, action)?;
            count += 1;
        }
        Ok(count)
    }
}
