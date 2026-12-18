//! Host-managed notes. Only explicit, non-transitive grants can cross conversations.
use crate::Channel;
use serde::Serialize;

pub const SERVER: &str = "agent-harness-memory";
pub const SEARCH: &str = "memory_search";
pub const GET: &str = "memory_get";

#[derive(Debug, Serialize)]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub channel: Channel,
    pub name: String,
    pub request: String,
}

/// A read must enforce the matching tool and direct source grants in one snapshot.
#[derive(Clone, Copy)]
pub enum MemoryQuery<'a> {
    Get(&'a str),
    Search { query: &'a str, limit: u8 },
}

impl MemoryQuery<'_> {
    pub fn tool(self) -> &'static str {
        match self {
            Self::Get(_) => GET,
            Self::Search { .. } => SEARCH,
        }
    }
}
