//! Optional synchronous adapter. Each non-replayed request owns one engine session.
use super::{Claim, Error, Harness, Key, Start, State, Turn, validate};
pub use agentpools::CancellationToken;
use agentpools::{AgentBackend, AgentSession};
pub use agentpools_acp_engine::AcpEngineConfig;
use agentpools_acp_engine::{AcpEngineBackend, AcpEngineError, AcpEnginePrompt};

#[derive(Debug, thiserror::Error)]
pub enum AcpError {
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
    Ok(format!(
        "acp/{}/{}/{}",
        config.engine_runtime.len(),
        config.engine_runtime,
        profile
    ))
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
        if cancel.is_cancelled() {
            return Err(AcpError::Cancelled);
        }
        let Some(claim) = self.claim_next(key, &runtime(config, profile)?)? else {
            return Ok(None);
        };
        self.execute_acp(claim, config, cancel).map(Some)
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
        let runtime = runtime(config, profile)?;
        if cancel.is_cancelled() {
            return Err(AcpError::Cancelled);
        }
        let (ticket, resume) = match self.begin(key, &runtime, request, input)? {
            Start::Replay { output } => return Ok(output),
            Start::Ready { ticket, resume } => (ticket, resume),
        };
        let claim = Claim {
            ticket,
            resume,
            request: request.into(),
            input: input.into(),
        };
        Ok(self.execute_acp(claim, config, cancel)?.output)
    }

    fn execute_acp(
        &mut self,
        claim: Claim,
        config: &AcpEngineConfig,
        cancel: &CancellationToken,
    ) -> Result<Turn, AcpError> {
        let Claim {
            ticket,
            resume,
            request,
            input,
        } = claim;
        let mut cfg = config.clone();
        cfg.ephemeral = false;
        cfg.restore_policy = resume.as_ref().map(|_| "restore-only".into());
        cfg.resume_session_id = resume;
        cfg.suppress_replay_updates = Some(true);
        let mut session = match AcpEngineBackend.open_with_cancellation(&cfg, cancel) {
            Ok(session) => session,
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
        if let Err(error) = self.bind(&ticket, session.session_id()) {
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
