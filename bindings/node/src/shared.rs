use super::{Failure, NativeCall, encode, engine_config};
use agent_harness::{
    Key,
    acp::{CancellationToken, SharedAcp},
};
use agentpools_acp_engine::AcpEngineAgentOptions;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    workspace: String,
    principal: String,
    profile: String,
    engine: AcpEngineAgentOptions,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Operation {
    Ask {
        key: Key,
        request: String,
        input: String,
    },
    Enqueue {
        key: Key,
        request: String,
        input: String,
    },
    RunNext {
        key: Key,
    },
}

#[napi]
pub struct NativeShared {
    owner: Option<Arc<SharedAcp>>,
}

#[napi]
impl NativeShared {
    #[napi(constructor)]
    pub fn new(path: String, options: Value) -> Result<Self> {
        let cfg: Options = serde_json::from_value(options)
            .map_err(|_| Error::from_reason("invalid shared agent configuration"))?;
        let engine = engine_config(cfg.engine).map_err(|e| Error::from_reason(e.to_string()))?;
        let owner = SharedAcp::new(path, &cfg.workspace, &cfg.principal, &cfg.profile, engine)
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(Self {
            owner: Some(Arc::new(owner)),
        })
    }
    #[napi]
    pub fn execute(&self, command: Value, call: &NativeCall) -> Result<AsyncTask<SharedTask>> {
        let owner = self
            .owner
            .clone()
            .ok_or_else(|| Error::from_reason("shared bridge closed"))?;
        let action = serde_json::from_value(command)
            .map_err(|_| Error::from_reason("invalid shared command"))?;
        Ok(AsyncTask::new(SharedTask {
            work: Some((owner, action)),
            token: call.token.clone(),
        }))
    }
    #[napi]
    pub fn close(&mut self) -> AsyncTask<CloseTask> {
        AsyncTask::new(CloseTask(self.owner.take()))
    }
}

pub struct SharedTask {
    work: Option<(Arc<SharedAcp>, Operation)>,
    token: CancellationToken,
}
impl Operation {
    fn run(
        self,
        owner: &SharedAcp,
        token: &CancellationToken,
    ) -> std::result::Result<String, Failure> {
        match self {
            Self::Ask {
                key,
                request,
                input,
            } => encode(owner.ask(&key, &request, &input, token)?),
            Self::Enqueue {
                key,
                request,
                input,
            } => encode(owner.enqueue(&key, &request, &input)?),
            Self::RunNext { key } => encode(owner.run_next(&key, token)?),
        }
    }
}

impl Task for SharedTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (owner, action) = self
            .work
            .take()
            .ok_or_else(|| Error::from_reason("command already executed"))?;
        if self.token.is_cancelled() {
            return Err(Error::from_reason("cancelled before execution"));
        }
        action
            .run(&owner, &self.token)
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}

// Dropping the last backend reference waits for process teardown off the JS thread.
pub struct CloseTask(Option<Arc<SharedAcp>>);
impl Task for CloseTask {
    type Output = ();
    type JsValue = ();
    fn compute(&mut self) -> Result<()> {
        drop(self.0.take());
        Ok(())
    }
    fn resolve(&mut self, _: Env, _: ()) -> Result<()> {
        Ok(())
    }
}
