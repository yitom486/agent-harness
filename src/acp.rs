//! Optional synchronous adapter. Each non-replayed request owns one engine session.
use super::{Claim, Error, Harness, Key, Start, State, Turn, validate};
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

impl Harness {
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
            if cancel.is_cancelled() {
                return Err(AcpError::Cancelled);
            }
            let Some(claim) = self.claim_next(key, &runtime(route.config, profile)?)? else {
                return Ok((None, "empty"));
            };
            Ok((Some(self.execute_acp(claim, route, cancel)?), "completed"))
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
            let runtime = runtime(route.config, profile)?;
            if cancel.is_cancelled() {
                return Err(AcpError::Cancelled);
            }
            let (ticket, resume) = match self.begin(key, &runtime, request, input)? {
                Start::Replay { output } => return Ok((output, "replayed")),
                Start::Ready { ticket, resume } => (ticket, resume),
            };
            let claim = Claim {
                ticket,
                resume,
                request: request.into(),
                input: input.into(),
            };
            Ok((self.execute_acp(claim, route, cancel)?.output, "completed"))
        })
    }

    fn execute_acp(
        &mut self,
        claim: Claim,
        route: Route<'_>,
        cancel: &CancellationToken,
    ) -> Result<Turn, AcpError> {
        let Claim {
            ticket,
            resume,
            request,
            input,
        } = claim;
        let (session_id, mut session) = match route.open(resume, cancel) {
            Ok(opened) => opened,
            Err(AcpEngineError::Cancelled) => {
                self.confirm_cancel(&ticket)?;
                return Err(AcpError::Cancelled);
            }
            Err(error) => {
                self.cancel_open(&ticket)?;
                return Err(error.into());
            }
        };
        if cancel.is_cancelled() {
            session.close()?;
            self.confirm_cancel(&ticket)?;
            return Err(AcpError::Cancelled);
        }
        if let Err(error) = self.bind(&ticket, &session_id) {
            session.close()?;
            self.cancel_open(&ticket)?;
            return Err(error.into());
        }
        let response = session.run(AcpEnginePrompt::text(&input), cancel);
        // The original prompt must confirm cancellation. A cancel RPC acknowledgement
        // or close failure alone cannot release a dispatched request.
        session.close()?;
        let response = match response {
            Err(AcpEngineError::Cancelled) => {
                self.confirm_cancel(&ticket)?;
                return Err(AcpError::Cancelled);
            }
            other => other?,
        };
        if response.stop_reason != "end_turn" {
            return Err(AcpError::Incomplete(response.stop_reason));
        }
        self.complete(&ticket, &response.text)?;
        Ok(Turn {
            request,
            input,
            output: response.text,
        })
    }
}
