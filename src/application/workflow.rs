use super::Harness;
use crate::{
    Channel, Checkpoint, Error, Key, PendingStep, Result, Step, StepAction, StepClaim, StepResult,
    Ticket, UnfinishedWorkflow, ports::WorkflowStore, validate,
};
use std::collections::HashSet;

fn validate_run(key: &Key, run: &str) -> Result<()> {
    validate(&key.parts())?;
    validate(&[run])
}

impl<S: WorkflowStore> Harness<S> {
    /// Create the entire plan atomically. Reopening with the same plan is a no-op.
    pub fn start_workflow(&mut self, key: &Key, run: &str, steps: &[Step]) -> Result<()> {
        validate_run(key, run)?;
        if steps.is_empty() {
            return Err(Error::Invalid);
        }
        let mut ids = HashSet::new();
        for step in steps {
            validate(&[&step.id])?;
            if !ids.insert(&step.id) || step.input.trim().is_empty() {
                return Err(Error::Invalid);
            }
        }
        self.store.start_workflow(key, run, steps)
    }

    pub fn workflow(&self, key: &Key, run: &str) -> Result<Vec<Checkpoint>> {
        validate_run(key, run)?;
        self.store.workflow(key, run)
    }

    pub fn unfinished_workflows(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<UnfinishedWorkflow>> {
        validate(&[workspace, principal])?;
        self.store
            .unfinished_workflows(workspace, principal, channel)
    }

    /// None means every step completed. Active and terminated workflows return errors.
    pub fn claim_step(&mut self, key: &Key, run: &str) -> Result<Option<StepClaim>> {
        validate_run(key, run)?;
        self.store.claim_step(key, run)
    }

    pub fn pending_step(&self, key: &Key, run: &str) -> Result<Option<PendingStep>> {
        validate_run(key, run)?;
        self.store.pending_step(key, run)
    }

    pub fn update_step(
        &mut self,
        key: &Key,
        run: &str,
        ticket: &Ticket,
        action: StepAction,
    ) -> Result<()> {
        validate_run(key, run)?;
        validate(&[ticket.as_str()])?;
        if matches!(&action, StepAction::Complete { output } if output.trim().is_empty()) {
            return Err(Error::Invalid);
        }
        self.store.update_step(key, run, ticket, action)
    }

    pub fn cancel_workflow(&mut self, key: &Key, run: &str) -> Result<()> {
        validate_run(key, run)?;
        self.store.cancel_workflow(key, run)
    }

    /// Execute at most one step outside all storage transactions. The callback
    /// receives the stable effect ID, never the claim ticket. Any error or panic
    /// after dispatch leaves an uncertain receipt for explicit reconciliation.
    pub fn run_step(
        &mut self,
        key: &Key,
        run: &str,
        execute: impl FnOnce(&mut Self, &Step, &str) -> Result<String>,
    ) -> Result<Option<StepResult>> {
        let Some(StepClaim {
            step,
            ticket,
            effect_id,
        }) = self.claim_step(key, run)?
        else {
            return Ok(None);
        };
        self.update_step(key, run, &ticket, StepAction::Dispatch)?;
        let output = execute(self, &step, &effect_id)?;
        self.update_step(
            key,
            run,
            &ticket,
            StepAction::Complete {
                output: output.clone(),
            },
        )?;
        Ok(Some(StepResult {
            id: step.id,
            output,
        }))
    }
}
