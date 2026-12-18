//! Read-only MCP service. The trusted host binds a single identity at startup.
use crate::{APPLICATION_ID, Error, Harness, Key, SCHEMA_VERSION, memory::SERVER, validate};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, tool::ToolCallContext, wrapper::Parameters},
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_router,
};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    /// Literal substring to search for in curated notes.
    query: String,
    /// Maximum number of matches, from 1 to 20. Defaults to 5.
    limit: Option<u8>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Lookup {
    /// Opaque note identifier from a prior search.
    id: String,
}

#[derive(Clone)]
pub struct MemoryServer {
    db: Arc<Mutex<Harness>>,
    reader: Key,
    tools: ToolRouter<Self>,
}

fn failure() -> ErrorData {
    ErrorData::internal_error("Memory storage unavailable", None)
}

impl MemoryServer {
    /// Require an existing database. Only the trusted application may migrate it.
    pub fn open(path: impl AsRef<Path>, reader: Key) -> crate::Result<Self> {
        validate(&reader.params())?;
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(Duration::from_secs(5))?;
        let id: i32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if (id, version) != (APPLICATION_ID, SCHEMA_VERSION) {
            return Err(Error::DatabaseFormat);
        }
        Ok(Self {
            db: Arc::new(Mutex::new(Harness(db))),
            reader,
            tools: Self::tool_router(),
        })
    }

    async fn read<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Harness, &Key) -> crate::Result<T> + Send + 'static,
    ) -> Result<T, ErrorData> {
        let guard = self.db.clone().lock_owned().await;
        let key = self.reader.clone();
        tokio::task::spawn_blocking(move || {
            op(&guard, &key).map_err(|e| match e {
                Error::Invalid => ErrorData::invalid_params("Invalid memory query or limit", None),
                Error::Denied => ErrorData::invalid_params("Tool unavailable", None),
                _ => failure(),
            })
        })
        .await
        .map_err(|_| failure())?
    }
}

#[tool_router]
impl MemoryServer {
    #[tool(
        description = "Search approved notes in authorized conversations. Returns note text and provenance, never the original transcript."
    )]
    async fn memory_search(
        &self,
        Parameters(args): Parameters<Search>,
    ) -> Result<CallToolResult, ErrorData> {
        let notes = self
            .read(move |db, key| db.search_memory(key, &args.query, args.limit.unwrap_or(5)))
            .await?;
        Ok(CallToolResult::structured(json!({"memories":notes})))
    }

    #[tool(
        description = "Read one approved note by ID. Missing and inaccessible notes both return null."
    )]
    async fn memory_get(
        &self,
        Parameters(args): Parameters<Lookup>,
    ) -> Result<CallToolResult, ErrorData> {
        let note = self
            .read(move |db, key| db.get_memory(key, &args.id))
            .await?;
        Ok(CallToolResult::structured(json!({"memory":note})))
    }
}

impl ServerHandler for MemoryServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let all = self.tools.list_all();
        let tools = self
            .read(move |db, key| {
                let mut visible = Vec::new();
                for tool in all {
                    if db.tool_allowed(key, SERVER, &tool.name)? {
                        visible.push(tool);
                    }
                }
                Ok(visible)
            })
            .await?;
        Ok(ListToolsResult {
            tools,
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // Each handler checks the tool and source grants in the same snapshot as the read.
        self.tools
            .call(ToolCallContext::new(self, request, context))
            .await
    }
}
