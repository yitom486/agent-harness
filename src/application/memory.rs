use super::Harness;
use crate::{
    Error, Key, Result,
    memory::{Memory, MemoryQuery},
    ports::MemoryStore,
    validate,
};

impl<S: MemoryStore> Harness<S> {
    pub fn set_tool_access(
        &mut self,
        key: &Key,
        server: &str,
        tool: &str,
        allow: bool,
    ) -> Result<()> {
        validate(&key.parts())?;
        validate(&[server, tool])?;
        self.store.set_tool_access(key, server, tool, allow)
    }

    pub fn tool_allowed(&self, key: &Key, server: &str, tool: &str) -> Result<bool> {
        validate(&key.parts())?;
        validate(&[server, tool])?;
        self.store.tool_allowed(key, server, tool)
    }

    pub fn set_memory_access(&mut self, reader: &Key, source: &Key, allow: bool) -> Result<()> {
        if reader.workspace != source.workspace || reader.principal != source.principal {
            return Err(Error::Denied);
        }
        if reader.channel == source.channel && reader.name == source.name {
            return Err(Error::Invalid);
        }
        validate(&reader.parts())?;
        validate(&source.parts())?;
        self.store.set_memory_access(reader, source, allow)
    }

    pub fn remember(&mut self, source: &Key, request: &str, text: &str) -> Result<String> {
        validate(&source.parts())?;
        validate(&[request])?;
        if text.trim().is_empty() || text.len() > 4096 || text.contains('\0') {
            return Err(Error::Invalid);
        }
        self.store.remember(source, request, text)
    }

    pub fn forget(&mut self, source: &Key, id: &str) -> Result<bool> {
        validate(&source.parts())?;
        validate(&[id])?;
        self.store.forget(source, id)
    }

    pub fn search_memory(&self, reader: &Key, query: &str, limit: u8) -> Result<Vec<Memory>> {
        validate(&reader.parts())?;
        validate(&[query])?;
        if !(1..=20).contains(&limit) {
            return Err(Error::Invalid);
        }
        self.store
            .read_notes(reader, MemoryQuery::Search { query, limit })
    }

    pub fn get_memory(&self, reader: &Key, id: &str) -> Result<Option<Memory>> {
        validate(&reader.parts())?;
        validate(&[id])?;
        Ok(self.store.read_notes(reader, MemoryQuery::Get(id))?.pop())
    }
}
