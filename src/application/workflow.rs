use super::Harness;
use crate::{
    Channel, Checkpoint, Error, Key, PendingStep, Result, Step, StepAction, StepClaim, StepResult,
    Task, Ticket, UnfinishedWorkflow, ports::WorkflowStore, validate,
};
use std::collections::HashSet;

pub(super) fn validate_run(key: &Key, run: &str) -> Result<()> {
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
        validate_run(key, run)?;
        if parallelism == 0 {
            return Err(Error::Invalid);
        }
        validate_graph(tasks)?;
        self.store.start_graph(key, run, tasks, parallelism)
    }

    pub fn pending_steps(&self, key: &Key, run: &str) -> Result<Vec<PendingStep>> {
        validate_run(key, run)?;
        self.store.pending_steps(key, run)
    }
}
