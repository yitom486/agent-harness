//! Native host API. No network listener or application daemon.
pub use agent_harness::acp::{CancellationToken, Events, Interaction, SharedAcp, interaction};
use agent_harness::{
    Image, MAX_IMAGE_BYTES, MAX_IMAGES,
    acp::{Control, Prompt},
};
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageInput {
    mime_type: String,
    data: String,
}

fn decode(images: Vec<ImageInput>) -> Result<Vec<Image>, Failure> {
    if images.len() > MAX_IMAGES {
        return Err("too many images".into());
    }
    let mut remaining = 2 * MAX_IMAGE_BYTES;
    images
        .into_iter()
        .map(|part| {
            if part.data.len() > MAX_IMAGE_BYTES.min(remaining).div_ceil(3) * 4 {
                return Err("image too large".into());
            }
            let data = STANDARD
                .decode(part.data)
                .map_err(|_| "invalid image encoding")?;
            remaining = remaining
                .checked_sub(data.len())
                .ok_or("image budget exceeded")?;
            Ok(Image::new(&part.mime_type, data)?)
        })
        .collect()
}

use agent_harness::{
    Channel, Harness, Key, Step, StepAction, Task, Ticket, WorkflowPolicy, acp::AcpEngineConfig,
};
use agentpools_acp_engine::AcpEngineAgentOptions;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Command {
    StartGraph {
        key: Key,
        run: String,
        tasks: Vec<Task>,
        parallelism: u16,
        policy: Option<WorkflowPolicy>,
    },
    PendingSteps {
        key: Key,
        run: String,
    },
    StartWorkflow {
        key: Key,
        run: String,
        steps: Vec<Step>,
        policy: Option<WorkflowPolicy>,
    },
    WorkflowUsage {
        key: Key,
        run: String,
    },
    Workflow {
        key: Key,
        run: String,
    },
    ClaimStep {
        key: Key,
        run: String,
    },
    PendingStep {
        key: Key,
        run: String,
    },
    UpdateStep {
        key: Key,
        run: String,
        ticket: Ticket,
        action: StepAction,
    },
    CancelWorkflow {
        key: Key,
        run: String,
    },
    UnfinishedWorkflows {
        workspace: String,
        principal: String,
        channel: Channel,
    },
    TurnCounts {
        key: Key,
    },
    Ask {
        key: Key,
        profile: String,
        request: String,
        input: String,
        #[serde(default)]
        images: Vec<ImageInput>,
        engine: Box<AcpEngineAgentOptions>,
    },
    Enqueue {
        key: Key,
        profile: String,
        request: String,
        input: String,
        #[serde(default)]
        images: Vec<ImageInput>,
        engine: Box<AcpEngineAgentOptions>,
    },
    RunNext {
        key: Key,
        profile: String,
        engine: Box<AcpEngineAgentOptions>,
    },
    Status {
        key: Key,
        request: String,
    },
    CancelQueued {
        key: Key,
        request: String,
    },
    Pending {
        key: Key,
    },
    Recover {
        key: Key,
        ticket: Ticket,
        action: Recovery,
    },
    History {
        key: Key,
    },
    List {
        workspace: String,
        principal: String,
        channel: Channel,
    },
    Unfinished {
        workspace: String,
        principal: String,
        channel: Channel,
    },
    Remember {
        key: Key,
        request: String,
        text: String,
    },
    ReviseMemory {
        key: Key,
        request: String,
        id: String,
        revision: u32,
        text: String,
    },
    ForgetRevision {
        key: Key,
        id: String,
        revision: u32,
    },
    Forget {
        key: Key,
        id: String,
    },
    SetToolAccess {
        key: Key,
        server: String,
        tool: String,
        allow: bool,
    },
    ToolAllowed {
        key: Key,
        server: String,
        tool: String,
    },
    SetMemoryAccess {
        key: Key,
        source: Key,
        allow: bool,
    },
    SearchMemory {
        key: Key,
        query: String,
        limit: u8,
        #[serde(default, rename = "allTerms")]
        all_terms: bool,
    },
    GetMemory {
        key: Key,
        id: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Recovery {
    Release,
    ConfirmCancel,
    Abandon,
    Complete { output: String },
}

pub type Failure = Box<dyn std::error::Error>;
fn engine_config(options: AcpEngineAgentOptions) -> std::result::Result<AcpEngineConfig, Failure> {
    if options.auto_approve_permissions
        || options.shared_process.is_some()
        || options.resume_session_id.is_some()
        || options.restore_policy.is_some()
        || options.suppress_replay_updates.is_some()
    {
        return Err("unsupported permission or session lifecycle override".into());
    }
    Ok(options.into_config(0)?)
}
fn encode(value: impl Serialize) -> std::result::Result<String, Failure> {
    Ok(serde_json::to_string(&value)?)
}

impl Command {
    pub fn execute(
        self,
        path: &str,
        cancel: &CancellationToken,
        interaction: Option<Interaction>,
    ) -> Result<String, Failure> {
        if !std::path::Path::new(path).is_absolute() || path.contains('\0') {
            return Err("an absolute database path is required".into());
        }
        if cancel.is_cancelled() {
            return Err("cancelled before execution".into());
        }
        self.run(
            &mut Harness::open(path)?,
            Control {
                cancel,
                interaction,
            },
        )
    }

    fn run(self, db: &mut Harness, control: Control<'_>) -> std::result::Result<String, Failure> {
        use Command::*;
        match self {
            StartGraph {
                key,
                run,
                tasks,
                parallelism,
                policy,
            } => encode(db.start_graph_with_policy(&key, &run, &tasks, parallelism, policy)?),
            WorkflowUsage { key, run } => encode(db.workflow_usage(&key, &run)?),
            PendingSteps { key, run } => encode(db.pending_steps(&key, &run)?),
            StartWorkflow {
                key,
                run,
                steps,
                policy,
            } => encode(db.start_workflow_with_policy(&key, &run, &steps, policy)?),
            Workflow { key, run } => encode(db.workflow(&key, &run)?),
            ClaimStep { key, run } => encode(db.claim_step(&key, &run)?),
            PendingStep { key, run } => encode(db.pending_step(&key, &run)?),
            UpdateStep {
                key,
                run,
                ticket,
                action,
            } => encode(db.update_step(&key, &run, &ticket, action)?),
            CancelWorkflow { key, run } => encode(db.cancel_workflow(&key, &run)?),
            UnfinishedWorkflows {
                workspace,
                principal,
                channel,
            } => encode(db.unfinished_workflows(&workspace, &principal, channel)?),
            TurnCounts { key } => encode(db.turn_counts(&key)?),
            Ask {
                key,
                profile,
                request,
                input,
                images,
                engine,
            } => encode(db.ask_acp_with(
                &key,
                &profile,
                &request,
                Prompt {
                    text: &input,
                    images: &decode(images)?,
                },
                &engine_config(*engine)?,
                control,
            )?),
            Enqueue {
                key,
                profile,
                request,
                input,
                images,
                engine,
            } => encode(db.enqueue_acp_prompt(
                &key,
                &profile,
                &request,
                Prompt {
                    text: &input,
                    images: &decode(images)?,
                },
                &engine_config(*engine)?,
            )?),
            RunNext {
                key,
                profile,
                engine,
            } => encode(db.run_next_acp_with(&key, &profile, &engine_config(*engine)?, control)?),
            Status { key, request } => encode(db.status(&key, &request)?),
            CancelQueued { key, request } => encode(db.cancel_queued(&key, &request)?),
            Pending { key } => encode(db.pending(&key)?),
            Recover {
                key,
                ticket,
                action,
            } => {
                let pending = db.pending(&key)?.ok_or(agent_harness::Error::Stale)?;
                if pending.ticket != ticket {
                    return Err(agent_harness::Error::Stale.into());
                }
                match action {
                    Recovery::Release => db.cancel_open(&ticket)?,
                    Recovery::ConfirmCancel => db.confirm_cancel(&ticket)?,
                    Recovery::Abandon => db.abandon(&ticket)?,
                    Recovery::Complete { output } => db.complete(&ticket, &output)?,
                };
                encode(())
            }
            History { key } => encode(db.history(&key)?),
            List {
                workspace,
                principal,
                channel,
            } => encode(db.list(&workspace, &principal, channel)?),
            Unfinished {
                workspace,
                principal,
                channel,
            } => encode(db.unfinished(&workspace, &principal, channel)?),
            Remember { key, request, text } => encode(db.remember(&key, &request, &text)?),
            ReviseMemory {
                key,
                request,
                id,
                revision,
                text,
            } => encode(db.revise_memory(&key, &request, &id, revision, &text)?),
            ForgetRevision { key, id, revision } => {
                encode(db.forget_revision(&key, &id, revision)?)
            }
            Forget { key, id } => encode(db.forget(&key, &id)?),
            SetToolAccess {
                key,
                server,
                tool,
                allow,
            } => encode(db.set_tool_access(&key, &server, &tool, allow)?),
            ToolAllowed { key, server, tool } => encode(db.tool_allowed(&key, &server, &tool)?),
            SetMemoryAccess { key, source, allow } => {
                encode(db.set_memory_access(&key, &source, allow)?)
            }
            SearchMemory {
                key,
                query,
                limit,
                all_terms,
            } => encode(if all_terms {
                db.search_memory_terms(&key, &query, limit)?
            } else {
                db.search_memory(&key, &query, limit)?
            }),
            GetMemory { key, id } => encode(db.get_memory(&key, &id)?),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    workspace: String,
    principal: String,
    profile: String,
    engine: AcpEngineAgentOptions,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Ask {
        key: Key,
        request: String,
        input: String,
        #[serde(default)]
        images: Vec<ImageInput>,
    },
    Enqueue {
        key: Key,
        request: String,
        input: String,
        #[serde(default)]
        images: Vec<ImageInput>,
    },
    RunNext {
        key: Key,
    },
}

impl Options {
    pub fn open(self, path: &str) -> Result<SharedAcp, Failure> {
        if path.contains('\0') {
            return Err("invalid database path".into());
        }
        let engine = engine_config(self.engine)?;
        Ok(SharedAcp::new(
            path,
            &self.workspace,
            &self.principal,
            &self.profile,
            engine,
        )?)
    }
}
impl Operation {
    pub fn run(
        self,
        owner: &SharedAcp,
        token: &CancellationToken,
        interaction: Option<Interaction>,
    ) -> std::result::Result<String, Failure> {
        let control = Control {
            cancel: token,
            interaction,
        };
        if token.is_cancelled() {
            return Err("cancelled before execution".into());
        }
        match self {
            Self::Ask {
                key,
                request,
                input,
                images,
            } => encode(owner.ask_with(
                &key,
                &request,
                Prompt {
                    text: &input,
                    images: &decode(images)?,
                },
                control,
            )?),
            Self::Enqueue {
                key,
                request,
                input,
                images,
            } => encode(owner.enqueue_prompt(
                &key,
                &request,
                Prompt {
                    text: &input,
                    images: &decode(images)?,
                },
            )?),
            Self::RunNext { key } => encode(owner.run_next_with(&key, control)?),
        }
    }
}
