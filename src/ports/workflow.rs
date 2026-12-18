use crate::{
    Channel, Checkpoint, Key, PendingStep, Result, Step, StepAction, StepClaim, Task, Ticket,
    UnfinishedWorkflow, WorkflowPolicy, WorkflowUsage,
};

/// Each operation is atomic and scoped by the full conversation identity and run.
/// Preserve plan order, reject plan drift and never reclaim an active step by age.
/// Claim only ready tasks within the persisted concurrency limit. Ordered plans
/// have a limit of one. Expansion commits with the parent result and gates all
/// existing successors on completion of the child graph. Rotate tickets on every claim,
/// preserve effect IDs, and enforce transitions against the current ticket and phase.
pub trait WorkflowStore {
    fn start_graph(
        &mut self,
        key: &Key,
        run: &str,
        tasks: &[Task],
        parallelism: u16,
        policy: Option<WorkflowPolicy>,
    ) -> Result<()>;
    fn start_workflow(
        &mut self,
        key: &Key,
        run: &str,
        steps: &[Step],
        policy: Option<WorkflowPolicy>,
    ) -> Result<()>;
    fn workflow_usage(&self, key: &Key, run: &str) -> Result<WorkflowUsage>;
    fn workflow(&self, key: &Key, run: &str) -> Result<Vec<Checkpoint>>;
    fn unfinished_workflows(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<UnfinishedWorkflow>>;
    fn claim_step(&mut self, key: &Key, run: &str) -> Result<Option<StepClaim>>;
    fn pending_steps(&self, key: &Key, run: &str) -> Result<Vec<PendingStep>>;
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
