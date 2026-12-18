use crate::{
    Channel, Checkpoint, Key, PendingStep, Result, Step, StepAction, StepClaim, Ticket,
    UnfinishedWorkflow,
};

/// Each operation is atomic and scoped by the full conversation identity and run.
/// Preserve plan order, reject plan drift and never reclaim an active step by age.
/// Only the earliest incomplete step may be claimed. Rotate tickets on every claim,
/// preserve effect IDs, and enforce transitions against the current ticket and phase.
pub trait WorkflowStore {
    fn start_workflow(&mut self, key: &Key, run: &str, steps: &[Step]) -> Result<()>;
    fn workflow(&self, key: &Key, run: &str) -> Result<Vec<Checkpoint>>;
    fn unfinished_workflows(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<UnfinishedWorkflow>>;
    fn claim_step(&mut self, key: &Key, run: &str) -> Result<Option<StepClaim>>;
    fn pending_step(&self, key: &Key, run: &str) -> Result<Option<PendingStep>>;
    fn update_step(
        &mut self,
        key: &Key,
        run: &str,
        ticket: &Ticket,
        action: StepAction,
    ) -> Result<()>;
    /// Only cancel unclaimed work. Never clear an active step.
    fn cancel_workflow(&mut self, key: &Key, run: &str) -> Result<()>;
}
