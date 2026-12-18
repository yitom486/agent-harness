//! Optional synchronous adapter. Each non-replayed request owns one engine session.
use super::{Error, Harness, Key, Start, validate};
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
    #[error("cancelled before dispatch")]
    Cancelled,
    #[error("no complete answer, stop reason: {0}")]
    Incomplete(String),
}

impl Harness {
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
        validate(&[&config.engine_runtime, profile])?;
        let runtime = format!(
            "acp/{}/{}/{}",
            config.engine_runtime.len(),
            config.engine_runtime,
            profile
        );
        if cancel.is_cancelled() {
            return Err(AcpError::Cancelled);
        }
        let (ticket, resume) = match self.begin(key, &runtime, request, input)? {
            Start::Replay { output } => return Ok(output),
            Start::Ready { ticket, resume } => (ticket, resume),
        };
        let mut cfg = config.clone();
        cfg.ephemeral = false;
        cfg.restore_policy = resume.as_ref().map(|_| "restore-only".into());
        cfg.resume_session_id = resume;
        cfg.suppress_replay_updates = Some(true);
        let mut session = match AcpEngineBackend.open_with_cancellation(&cfg, cancel) {
            Ok(session) => session,
            Err(error) => {
                self.cancel_open(&ticket)?;
                return Err(error.into());
            }
        };
        let binding = if cancel.is_cancelled() {
            Err(AcpError::Cancelled)
        } else {
            self.bind(&ticket, session.session_id())
                .map_err(AcpError::from)
        };
        if let Err(error) = binding {
            let closed = session.close();
            self.cancel_open(&ticket)?;
            closed?;
            return Err(error);
        }
        let response = session.run(AcpEnginePrompt::text(input), cancel);
        let closed = session.close();
        let response = response?;
        closed?;
        if response.stop_reason != "end_turn" {
            return Err(AcpError::Incomplete(response.stop_reason));
        }
        self.complete(&ticket, &response.text)?;
        Ok(response.text)
    }
}
