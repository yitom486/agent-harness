//! Explicit notes are separate from native session history and compression.
use crate::Channel;
use serde::Serialize;

pub const SERVER: &str = "agent-harness-memory";
pub const SEARCH: &str = "memory_search";
pub const GET: &str = "memory_get";
pub const WRITE: &str = "memory_write";
pub const UPDATE: &str = "memory_update";
pub const FORGET: &str = "memory_forget";

/// The current editor. An agent cannot modify host-curated notes.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    Host,
    Agent,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    pub text: String,
    pub channel: Channel,
    pub name: String,
    pub request: String,
    pub updated_request: String,
    pub author: Author,
    pub revision: u32,
    pub created_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
}

/// A read must enforce the matching tool and direct source grants in one snapshot.
#[derive(Clone, Copy)]
pub enum MemoryQuery<'a> {
    Get(&'a str),
    Search { query: &'a str, limit: u8 },
    AllTerms { query: &'a str, limit: u8 },
}

impl MemoryQuery<'_> {
    pub fn tool(self) -> &'static str {
        match self {
            Self::Get(_) => GET,
            Self::Search { .. } | Self::AllTerms { .. } => SEARCH,
        }
    }
}
