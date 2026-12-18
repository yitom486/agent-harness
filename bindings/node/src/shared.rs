use super::NativeCall;
use agent_harness_host::{CancellationToken, Operation, Options, SharedAcp};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::Value;
use std::sync::Arc;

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
        let owner = cfg
            .open(&path)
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
            live: call.live.lock().unwrap().take(),
        }))
    }
    #[napi]
    pub fn close(&mut self) -> AsyncTask<CloseTask> {
        AsyncTask::new(CloseTask(self.owner.take()))
    }
}

pub struct SharedTask {
    live: Option<agent_harness_host::Interaction>,
    work: Option<(Arc<SharedAcp>, Operation)>,
    token: CancellationToken,
}
impl Task for SharedTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let (owner, action) = self
            .work
            .take()
            .ok_or_else(|| Error::from_reason("command already executed"))?;
        action
            .run(&owner, &self.token, self.live.take())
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
