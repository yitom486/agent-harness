//! Explicitly scoped process reuse, with no global pool or credential cache.
use super::{AcpEngineConfig, AcpError, CancellationToken, Control, Prompt, Route, runtime};
use crate::{Error, Harness, Key, State, Turn, validate};
use agentpools_acp_engine::SharedAcpEngineBackend;
use std::path::{Path, PathBuf};

/// One database, owner, and immutable agent profile. Share via Arc between workers.
/// Only use with an agent capable of multiple simultaneous native sessions.
/// Dropping the last owner tears down the bridge through AgentPools.
pub struct SharedAcp {
    path: PathBuf,
    workspace: String,
    principal: String,
    profile: String,
    config: AcpEngineConfig,
    backend: SharedAcpEngineBackend,
}

impl SharedAcp {
    /// Construction is lazy. The first non-replayed prompt starts the bridge.
    pub fn new(
        path: impl AsRef<Path>,
        workspace: &str,
        principal: &str,
        profile: &str,
        config: AcpEngineConfig,
    ) -> Result<Self, AcpError> {
        validate(&[workspace, principal])?;
        runtime(&config, profile)?;
        if !path.as_ref().is_absolute() {
            return Err(Error::Invalid.into());
        }
        if config.engine_runtime == "pi-native" {
            return Err(AcpError::SingleSession);
        }
        Ok(Self {
            path: path.as_ref().to_owned(),
            workspace: workspace.into(),
            principal: principal.into(),
            profile: profile.into(),
            config,
            backend: SharedAcpEngineBackend::new(),
        })
    }

    fn ledger(&self, key: &Key) -> Result<Harness, Error> {
        if key.workspace != self.workspace || key.principal != self.principal {
            return Err(Error::Denied);
        }
        Harness::open(&self.path)
    }
    fn route(&self) -> Route<'_> {
        Route {
            config: &self.config,
            shared: Some(&self.backend),
        }
    }
    pub fn ask(
        &self,
        key: &Key,
        request: &str,
        input: &str,
        cancel: &CancellationToken,
    ) -> Result<String, AcpError> {
        self.ask_with(
            key,
            request,
            Prompt {
                text: input,
                images: &[],
            },
            cancel.into(),
        )
    }
    pub fn ask_with(
        &self,
        key: &Key,
        request: &str,
        input: Prompt<'_>,
        control: Control<'_>,
    ) -> Result<String, AcpError> {
        self.ledger(key)?
            .ask_via(key, &self.profile, request, input, self.route(), control)
    }
    pub fn enqueue(&self, key: &Key, request: &str, input: &str) -> Result<State, Error> {
        self.enqueue_prompt(
            key,
            request,
            Prompt {
                text: input,
                images: &[],
            },
        )
    }
    pub fn enqueue_prompt(
        &self,
        key: &Key,
        request: &str,
        input: Prompt<'_>,
    ) -> Result<State, Error> {
        self.ledger(key)?
            .enqueue_acp_prompt(key, &self.profile, request, input, &self.config)
    }
    pub fn run_next(
        &self,
        key: &Key,
        cancel: &CancellationToken,
    ) -> Result<Option<Turn>, AcpError> {
        self.run_next_with(key, cancel.into())
    }
    pub fn run_next_with(&self, key: &Key, control: Control<'_>) -> Result<Option<Turn>, AcpError> {
        self.ledger(key)?
            .run_next_via(key, &self.profile, self.route(), control)
    }
}
