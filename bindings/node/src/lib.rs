mod shared;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::Value;
use std::{sync::Mutex, time::Duration};
use turnforge_host::{CancellationToken, Command, Events, Interaction, interaction};

#[napi]
pub fn prepare_control(state: String, command: String) -> Result<String> {
    let parse =
        |s: &str| serde_json::from_str(s).map_err(|_| Error::from_reason("invalid session state"));
    turnforge_host::session_controls::plan(&parse(&state)?, parse(&command)?)
        .map(|v| v.to_string())
        .map_err(Error::from_reason)
}

#[napi]
pub struct NativeCall {
    live: Mutex<Option<Interaction>>,
    events: Option<Events>,
    token: CancellationToken,
}

#[napi]
impl NativeCall {
    #[napi(factory)]
    pub fn create(timeout: Option<u32>, automatic: Option<bool>) -> Self {
        let (live, events) = match timeout {
            Some(ms) => {
                let (tx, rx) = interaction(Duration::from_millis(ms.into()));
                (
                    Some(tx.with_auto_approval(automatic.unwrap_or(false))),
                    Some(rx),
                )
            }
            None => (None, None),
        };
        Self {
            live: Mutex::new(live),
            events,
            token: CancellationToken::default(),
        }
    }
    #[napi]
    pub fn drain(&self) -> Vec<Value> {
        let mut result = Vec::new();
        if let Some(events) = &self.events {
            while result.len() < 512 {
                let Ok(event) = events.recv_timeout(Duration::ZERO) else {
                    break;
                };
                result.push(event);
            }
        }
        result
    }
    #[napi]
    pub fn respond(&self, id: String, option: Option<String>) -> bool {
        self.events.as_ref().is_some_and(|e| e.respond(&id, option))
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
            live: self.live.lock().unwrap().take(),
        }))
    }
}

pub struct Execute {
    live: Option<Interaction>,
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
        cmd.execute(&self.path, &self.token, self.live.take())
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}
