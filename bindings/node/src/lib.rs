mod shared;
use agent_harness_host::{CancellationToken, Command};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::Value;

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
        cmd.execute(&self.path, &self.token)
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}
