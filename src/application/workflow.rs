use super::{Harness, attempt};
use crate::telemetry;
use crate::{
    Channel, Checkpoint, Error, Key, PendingStep, Result, Step, StepAction, StepClaim, StepResult,
    Task, Ticket, UnfinishedWorkflow, WorkflowPolicy, WorkflowUsage, ports::WorkflowStore,
    validate,
};
use std::collections::HashSet;

pub(super) fn validate_run(key: &Key, run: &str) -> Result<()> {
    validate(&key.parts())?;
    validate(&[run])
}

impl<S: WorkflowStore> Harness<S> {
    /// Create the entire plan atomically. Reopening with the same plan is a no-op.
    pub fn start_workflow(&mut self, key: &Key, run: &str, steps: &[Step]) -> Result<()> {
        self.start_workflow_with_policy(key, run, steps, None)
    }

    pub fn workflow_usage(&self, key: &Key, run: &str) -> Result<WorkflowUsage> {
        validate_run(key, run)?;
        self.store.workflow_usage(key, run)
    }

    pub fn start_workflow_with_policy(
        &mut self,
        key: &Key,
        run: &str,
        steps: &[Step],
        policy: impl Into<Option<WorkflowPolicy>>,
    ) -> Result<()> {
        let policy = policy.into();
        validate_run(key, run)?;
        if let Some(p) = policy {
            p.validate(steps.len())?;
        }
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
        telemetry::operation("start_workflow", || {
            self.store.start_workflow(key, run, steps, policy)
        })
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
        telemetry::operation("claim", || self.store.claim_step(key, run))
    }

    pub fn pending_step(&self, key: &Key, run: &str) -> Result<Option<PendingStep>> {
        validate_run(key, run)?;
        let mut steps = self.store.pending_steps(key, run)?;
        if steps.len() > 1 {
            return Err(Error::MultiplePending);
        }
        Ok(steps.pop())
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
        match &action {
            StepAction::Complete { output } | StepAction::Expand { output, .. }
                if output.trim().is_empty() =>
            {
                return Err(Error::Invalid);
            }
            StepAction::Expand { tasks, .. } => validate_graph(tasks)?,
            _ => (),
        }
        let op = match &action {
            StepAction::Dispatch => "dispatch",
            StepAction::Release => "release",
            StepAction::Complete { .. } => "complete",
            StepAction::Expand { .. } => "expand",
            StepAction::Abandon => "abandon",
            StepAction::RetryAfterNoEffect => "retry",
        };
        telemetry::operation(op, || self.store.update_step(key, run, ticket, action))
    }

    pub fn cancel_workflow(&mut self, key: &Key, run: &str) -> Result<()> {
        validate_run(key, run)?;
        telemetry::operation("cancel", || self.store.cancel_workflow(key, run))
    }

    /// Execute at most one step outside all storage transactions. The callback
    /// receives the stable effect ID, never the claim ticket. Only an explicit
    /// RetryableNoEffect error permits requeueing after dispatch.
    pub fn run_step(
        &mut self,
        key: &Key,
        run: &str,
        execute: impl FnOnce(&mut Self, &Step, &str) -> Result<String>,
    ) -> Result<Option<StepResult>> {
        let Some(claim) = self.claim_step(key, run)? else {
            return Ok(None);
        };
        telemetry::attempt(&claim).in_scope(|| {
            self.update_step(key, run, &claim.ticket, StepAction::Dispatch)?;
            let result = attempt::execute(&claim, |_| execute(self, &claim.step, &claim.effect_id));
            self.settle(key, run, claim, result).map(Some)
        })
    }
}

fn validate_graph(tasks: &[Task]) -> Result<()> {
    use petgraph::{algo::toposort, graph::DiGraph};
    use std::collections::HashMap;

    if tasks.is_empty() {
        return Err(Error::Invalid);
    }
    let mut graph = DiGraph::<(), (), usize>::default();
    let mut ids = HashMap::new();
    for task in tasks {
        validate(&[&task.id])?;
        if task.input.trim().is_empty() || ids.insert(&task.id, graph.add_node(())).is_some() {
            return Err(Error::Invalid);
        }
    }
    for task in tasks {
        let mut seen = HashSet::new();
        for dependency in &task.depends_on {
            let parent = ids.get(dependency).ok_or(Error::InvalidDependencies)?;
            if !seen.insert(parent) {
                return Err(Error::InvalidDependencies);
            }
            graph.add_edge(*parent, ids[&task.id], ());
        }
    }
    toposort(&graph, None).map_err(|_| Error::InvalidDependencies)?;
    Ok(())
}

impl<S: WorkflowStore> Harness<S> {
    /// The limit is shared across all hosts claiming this graph.
    pub fn start_graph(
        &mut self,
        key: &Key,
        run: &str,
        tasks: &[Task],
        parallelism: u16,
    ) -> Result<()> {
        self.start_graph_with_policy(key, run, tasks, parallelism, None)
    }

    pub fn start_graph_with_policy(
        &mut self,
        key: &Key,
        run: &str,
        tasks: &[Task],
        parallelism: u16,
        policy: impl Into<Option<WorkflowPolicy>>,
    ) -> Result<()> {
        let policy = policy.into();
        validate_run(key, run)?;
        if let Some(p) = policy {
            p.validate(tasks.len())?;
        }
        if parallelism == 0 {
            return Err(Error::Invalid);
        }
        validate_graph(tasks)?;
        telemetry::operation("start_graph", || {
            self.store.start_graph(key, run, tasks, parallelism, policy)
        })
    }

    pub fn pending_steps(&self, key: &Key, run: &str) -> Result<Vec<PendingStep>> {
        validate_run(key, run)?;
        telemetry::operation("pending", || self.store.pending_steps(key, run))
    }
}
