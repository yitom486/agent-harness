//! Native host API. No network listener or application daemon.
mod shared;
use agent_harness::{
    Channel, Harness, Key, Ticket,
    acp::{AcpEngineConfig, CancellationToken},
};
use agentpools_acp_engine::AcpEngineAgentOptions;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Command {
    Ask {
        key: Key,
        profile: String,
        request: String,
        input: String,
        engine: Box<AcpEngineAgentOptions>,
    },
    Enqueue {
        key: Key,
        profile: String,
        request: String,
        input: String,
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
    },
    GetMemory {
        key: Key,
        id: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Recovery {
    Release,
    ConfirmCancel,
    Abandon,
    Complete { output: String },
}

type Failure = Box<dyn std::error::Error>;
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
    fn run(
        self,
        db: &mut Harness,
        cancel: &CancellationToken,
    ) -> std::result::Result<String, Failure> {
        use Command::*;
        match self {
            Ask {
                key,
                profile,
                request,
                input,
                engine,
            } => encode(db.ask_acp(
                &key,
                &profile,
                &request,
                &input,
                &engine_config(*engine)?,
                cancel,
            )?),
            Enqueue {
                key,
                profile,
                request,
                input,
                engine,
            } => encode(db.enqueue_acp(
                &key,
                &profile,
                &request,
                &input,
                &engine_config(*engine)?,
            )?),
            RunNext {
                key,
                profile,
                engine,
            } => encode(db.run_next_acp(&key, &profile, &engine_config(*engine)?, cancel)?),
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
            SearchMemory { key, query, limit } => encode(db.search_memory(&key, &query, limit)?),
            GetMemory { key, id } => encode(db.get_memory(&key, &id)?),
        }
    }
}

#[napi]
pub struct NativeCall {
    token: CancellationToken,
}

#[napi]
impl NativeCall {
    #[napi(factory)]
    pub fn create() -> Self {
        Self {
            token: CancellationToken::default(),
        }
    }
    #[napi]
    pub fn cancel(&self) {
        self.token.cancel();
    }
    #[napi]
    pub fn execute(&self, path: String, command: Value) -> Result<AsyncTask<Execute>> {
        if !std::path::Path::new(&path).is_absolute() || path.contains('\0') {
            return Err(Error::from_reason("an absolute database path is required"));
        }
        let command = serde_json::from_value(command)
            .map_err(|_| Error::from_reason("invalid harness command or agent configuration"))?;
        Ok(AsyncTask::new(Execute {
            path,
            command: Some(command),
            token: self.token.clone(),
        }))
    }
}

pub struct Execute {
    path: String,
    command: Option<Command>,
    token: CancellationToken,
}
impl Task for Execute {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let cmd = self
            .command
            .take()
            .ok_or_else(|| Error::from_reason("command already executed"))?;
        if self.token.is_cancelled() {
            return Err(Error::from_reason("cancelled before execution"));
        }
        let mut db = Harness::open(&self.path).map_err(|e| Error::from_reason(e.to_string()))?;
        cmd.run(&mut db, &self.token)
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}
