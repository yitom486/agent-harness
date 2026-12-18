use crate::{
    Channel, Claim, Key, Pending, Result, Start, State, Ticket, Turn, TurnCounts, Unfinished,
    memory::{Author, Memory, MemoryQuery},
};
/// All operations are atomic. Only one opening or sent turn may exist per conversation.
/// Reserve before opening, bind the exact thread before dispatch, and never expire sent turns.
/// Reclaiming an opening turn must invalidate its old ticket. No transaction spans a model call.
pub trait ExecutionStore {
    fn begin(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
        images: &[crate::Image],
    ) -> Result<Start>;
    fn claim_next(&mut self, key: &Key, runtime: &str) -> Result<Option<Claim>>;
    fn bind(&mut self, ticket: &Ticket, thread: &str) -> Result<()>;
    fn complete(&mut self, ticket: &Ticket, output: &str) -> Result<()>;
    fn cancel_open(&mut self, ticket: &Ticket) -> Result<()>;
    fn confirm_cancel(&mut self, ticket: &Ticket) -> Result<()>;
}

/// Queue and history share the execution ledger. Requests are unique per key, including
/// terminal receipts. A direct call must never skip an earlier queued request.
pub trait ConversationStore {
    fn enqueue(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
        images: &[crate::Image],
    ) -> Result<State>;
    fn pending(&self, key: &Key) -> Result<Option<Pending>>;
    fn abandon(&mut self, ticket: &Ticket) -> Result<()>;
    fn cancel_queued(&mut self, key: &Key, request: &str) -> Result<()>;
    fn status(&self, key: &Key, request: &str) -> Result<Option<State>>;
    fn unfinished(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<Unfinished>>;
    fn history(&self, key: &Key) -> Result<Vec<Turn>>;
    fn list(&self, workspace: &str, principal: &str, channel: Channel) -> Result<Vec<String>>;
    fn turn_counts(&self, key: &Key) -> Result<TurnCounts>;
}

/// Reads must check tool permissions and source visibility in a single consistent snapshot.
/// Only completed source turns can back notes. Deny cross-owner or transitive access.
pub trait MemoryStore {
    fn set_tool_access(&mut self, key: &Key, server: &str, tool: &str, allow: bool) -> Result<()>;
    fn tool_allowed(&self, key: &Key, server: &str, tool: &str) -> Result<bool>;
    fn set_memory_access(&mut self, reader: &Key, source: &Key, allow: bool) -> Result<()>;
    /// Agent mutations require a live tool grant in the same transaction as the write.
    fn remember(
        &mut self,
        source: &Key,
        request: &str,
        text: &str,
        author: Author,
    ) -> Result<String>;
    fn revise(
        &mut self,
        source: &Key,
        request: &str,
        id: &str,
        revision: u32,
        text: &str,
        author: Author,
    ) -> Result<Option<u32>>;
    /// Only the trusted host may omit a revision. An agent is bound to a completed turn.
    fn forget(
        &mut self,
        source: &Key,
        id: &str,
        revision: Option<u32>,
        agent_request: Option<&str>,
    ) -> Result<bool>;
    fn read_notes(&self, reader: &Key, query: MemoryQuery<'_>) -> Result<Vec<Memory>>;
}
