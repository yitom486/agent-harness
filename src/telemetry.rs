//! No global subscriber or exporter. Hosts decide how to collect events.
use crate::{Harness, Key, Result, validate};
use serde::Serialize;

/// Current ledger inventory. Retries and replays do not inflate the figures.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct TurnCounts {
    pub queued: i64,
    pub opening: i64,
    pub sent: i64,
    pub done: i64,
    pub abandoned: i64,
    pub cancelled: i64,
}
impl Harness {
    pub fn turn_counts(&self, key: &Key) -> Result<TurnCounts> {
        validate(&key.params())?;
        Ok(self.0.query_row(
            "SELECT count(*) FILTER (WHERE phase='queued'), count(*) FILTER (WHERE phase='opening'),
                    count(*) FILTER (WHERE phase='sent'), count(*) FILTER (WHERE phase='done'),
                    count(*) FILTER (WHERE phase='abandoned'), count(*) FILTER (WHERE phase='cancelled')
             FROM turns t JOIN sessions s ON s.id=t.session
             WHERE s.workspace=? AND s.principal=? AND s.channel=? AND s.name=?",
            key.params(),
            |r| Ok(TurnCounts {
                queued: r.get(0)?,
                opening: r.get(1)?,
                sent: r.get(2)?,
                done: r.get(3)?,
                abandoned: r.get(4)?,
                cancelled: r.get(5)?,
            }),
        )?)
    }
}

#[cfg(feature = "acp")]
pub(crate) fn observe<T>(
    operation: &'static str,
    shared: bool,
    execute: impl FnOnce() -> std::result::Result<(T, &'static str), crate::acp::AcpError>,
) -> std::result::Result<T, crate::acp::AcpError> {
    use crate::acp::AcpError;
    let span = tracing::info_span!(target: "agent_harness::acp", "acp.turn", operation, shared);
    let _entered = span.enter();
    let started = std::time::Instant::now();
    let result = execute();
    let outcome = match &result {
        Ok((_, label)) => *label,
        Err(AcpError::Cancelled | AcpError::Ledger(crate::Error::Cancelled)) => "cancelled",
        Err(AcpError::Ledger(crate::Error::Pending)) => "pending",
        Err(AcpError::Ledger(_)) => "ledger_error",
        Err(AcpError::Engine(_)) => "engine_error",
        Err(AcpError::Incomplete(_)) => "incomplete",
        Err(AcpError::SingleSession) => "unsupported",
    };
    tracing::info!(target: "agent_harness::acp",
        operation, shared, outcome,
        elapsed_ms = started.elapsed().as_millis() as u64
    );
    result.map(|(value, _)| value)
}
