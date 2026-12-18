//! Optional synchronous adapter. Each non-replayed request owns one engine session.
use crate::{
    Error, Harness, Key, State, Turn,
    ports::{self, ConversationStore, ExecutionStore},
    validate,
};
pub use agentpools::CancellationToken;
use agentpools::{AgentBackend, AgentSession};
pub use agentpools_acp_engine::AcpEngineConfig;
use agentpools_acp_engine::{
    AcpEngineBackend, AcpEngineError, AcpEnginePrompt, AcpEngineResponse, SharedAcpEngineBackend,
};
mod shared;
pub use shared::SharedAcp;
type Session = Box<dyn AgentSession<AcpEnginePrompt, AcpEngineResponse, AcpEngineError>>;

struct Route<'a> {
    config: &'a AcpEngineConfig,
    shared: Option<&'a SharedAcpEngineBackend>,
}

impl Route<'_> {
    fn open(
        &self,
        resume: Option<String>,
        cancel: &CancellationToken,
    ) -> Result<(String, Session), AcpEngineError> {
        let mut cfg = self.config.clone();
        cfg.ephemeral = false;
        cfg.restore_policy = resume.as_ref().map(|_| "restore-only".into());
        cfg.resume_session_id = resume;
        cfg.suppress_replay_updates = Some(true);
        if let Some(backend) = self.shared {
            let session = backend.open_with_cancellation(&cfg, cancel)?;
            Ok((session.session_id().into(), Box::new(session)))
        } else {
            let session = AcpEngineBackend.open_with_cancellation(&cfg, cancel)?;
            Ok((session.session_id().into(), Box::new(session)))
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AcpError {
    #[error("pi-native supports one active session per connection, use isolated requests")]
    SingleSession,
    #[error(transparent)]
    Ledger(#[from] Error),
    #[error(transparent)]
    Engine(#[from] AcpEngineError),
    #[error("cancelled before dispatch or confirmed stopped by the engine")]
    Cancelled,
    #[error("no complete answer, stop reason: {0}")]
    Incomplete(String),
}

fn runtime(config: &AcpEngineConfig, profile: &str) -> Result<String, Error> {
    validate(&[&config.engine_runtime, profile])?;
    let name = format!(
        "acp/{}/{}/{}",
        config.engine_runtime.len(),
        config.engine_runtime,
        profile
    );
    validate(&[&name])?;
    Ok(name)
}

struct AcpRuntime<'a> {
    route: Route<'a>,
    profile: String,
    cancel: &'a CancellationToken,
}

struct AcpSession {
    id: String,
    session: Session,
    cancel: CancellationToken,
}

impl ports::RuntimeError for AcpError {
    fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

fn engine_failure(error: AcpEngineError) -> AcpError {
    match error {
        AcpEngineError::Cancelled => AcpError::Cancelled,
        other => other.into(),
    }
}

impl ports::Runtime for AcpRuntime<'_> {
    type Error = AcpError;
    type Session = AcpSession;

    fn profile(&self) -> &str {
        &self.profile
    }

    fn check_cancelled(&self) -> Result<(), AcpError> {
        if self.cancel.is_cancelled() {
            Err(AcpError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn open(&self, resume: Option<&str>) -> Result<AcpSession, AcpError> {
        let (id, session) = self
            .route
            .open(resume.map(str::to_owned), self.cancel)
            .map_err(engine_failure)?;
        Ok(AcpSession {
            id,
            session,
            cancel: self.cancel.clone(),
        })
    }
}

impl ports::Session for AcpSession {
    type Error = AcpError;

    fn id(&self) -> &str {
        &self.id
    }

    fn run(&mut self, input: &str) -> Result<String, AcpError> {
        let response = self
            .session
            .run(AcpEnginePrompt::text(input), &self.cancel)
            .map_err(engine_failure)?;
        if response.stop_reason != "end_turn" {
            return Err(AcpError::Incomplete(response.stop_reason));
        }
        Ok(response.text)
    }

    fn close(mut self) -> Result<(), AcpError> {
        self.session.close()?;
        Ok(())
    }
}

impl<S: ConversationStore> Harness<S> {
    /// Persist a request without storing credentials or launching a process.
    pub fn enqueue_acp(
        &mut self,
        key: &Key,
        profile: &str,
        request: &str,
        input: &str,
        config: &AcpEngineConfig,
    ) -> Result<State, Error> {
        self.enqueue(key, &runtime(config, profile)?, request, input)
    }
}

impl<S: ExecutionStore> Harness<S> {
    /// Execute at most one queued request. No automatic retries or background loops.
    pub fn run_next_acp(
        &mut self,
        key: &Key,
        profile: &str,
        config: &AcpEngineConfig,
        cancel: &CancellationToken,
    ) -> Result<Option<Turn>, AcpError> {
        self.run_next_via(
            key,
            profile,
            Route {
                config,
                shared: None,
            },
            cancel,
        )
    }

    fn run_next_via(
        &mut self,
        key: &Key,
        profile: &str,
        route: Route<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<Turn>, AcpError> {
        crate::telemetry::observe("run_next", route.shared.is_some(), || {
            let engine = AcpRuntime {
                profile: runtime(route.config, profile)?,
                route,
                cancel,
            };
            let result = self.run_next(key, &engine)?;
            let label = if result.is_some() {
                "completed"
            } else {
                "empty"
            };
            Ok((result, label))
        })
    }

    /// The host supplies a stable, non-secret profile identifying the agent and account.
    /// On failure inspect pending() before deciding whether a retry is safe.
    pub fn ask_acp(
        &mut self,
        key: &Key,
        profile: &str,
        request: &str,
        input: &str,
        config: &AcpEngineConfig,
        cancel: &CancellationToken,
    ) -> Result<String, AcpError> {
        self.ask_via(
            key,
            profile,
            request,
            input,
            Route {
                config,
                shared: None,
            },
            cancel,
        )
    }

    fn ask_via(
        &mut self,
        key: &Key,
        profile: &str,
        request: &str,
        input: &str,
        route: Route<'_>,
        cancel: &CancellationToken,
    ) -> Result<String, AcpError> {
        crate::telemetry::observe("ask", route.shared.is_some(), || {
            let engine = AcpRuntime {
                profile: runtime(route.config, profile)?,
                route,
                cancel,
            };
            self.ask_observed(key, request, input, &engine)
        })
    }
}
