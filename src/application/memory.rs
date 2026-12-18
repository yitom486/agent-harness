use super::Harness;
use crate::{
    Error, Key, Result,
    memory::{Author, Memory, MemoryQuery},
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
        self.save_note(source, request, text, Author::Host)
    }

    pub(crate) fn save_note(
        &mut self,
        source: &Key,
        request: &str,
        text: &str,
        author: Author,
    ) -> Result<String> {
        validate_note(source, request, text)?;
        self.store.remember(source, request, text, author)
    }

    /// Compare-and-swap. A stale, missing or foreign note returns None.
    pub fn revise_memory(
        &mut self,
        source: &Key,
        request: &str,
        id: &str,
        revision: u32,
        text: &str,
    ) -> Result<Option<u32>> {
        self.revise_note(source, request, id, revision, text, Author::Host)
    }

    pub(crate) fn revise_note(
        &mut self,
        source: &Key,
        request: &str,
        id: &str,
        revision: u32,
        text: &str,
        author: Author,
    ) -> Result<Option<u32>> {
        validate_note(source, request, text)?;
        validate_revision(id, revision)?;
        self.store
            .revise(source, request, id, revision, text, author)
    }

    /// Explicit, unconditional removal by a trusted host.
    pub fn forget(&mut self, source: &Key, id: &str) -> Result<bool> {
        validate(&source.parts())?;
        validate(&[id])?;
        self.store.forget(source, id, None, None)
    }

    pub fn forget_revision(&mut self, source: &Key, id: &str, revision: u32) -> Result<bool> {
        self.remove_note(source, id, revision, None)
    }

    pub(crate) fn remove_note(
        &mut self,
        source: &Key,
        id: &str,
        revision: u32,
        agent_request: Option<&str>,
    ) -> Result<bool> {
        validate(&source.parts())?;
        validate_revision(id, revision)?;
        if let Some(request) = agent_request {
            validate(&[request])?;
        }
        self.store.forget(source, id, Some(revision), agent_request)
    }

    pub fn search_memory_terms(&self, reader: &Key, query: &str, limit: u8) -> Result<Vec<Memory>> {
        validate_search(reader, query, limit)?;
        if query.split_whitespace().count() > 8 {
            return Err(Error::Invalid);
        }
        self.store
            .read_notes(reader, MemoryQuery::AllTerms { query, limit })
    }

    pub fn search_memory(&self, reader: &Key, query: &str, limit: u8) -> Result<Vec<Memory>> {
        validate_search(reader, query, limit)?;
        self.store
            .read_notes(reader, MemoryQuery::Search { query, limit })
    }

    pub fn get_memory(&self, reader: &Key, id: &str) -> Result<Option<Memory>> {
        validate(&reader.parts())?;
        validate(&[id])?;
        Ok(self.store.read_notes(reader, MemoryQuery::Get(id))?.pop())
    }
}

fn validate_note(source: &Key, request: &str, text: &str) -> Result<()> {
    validate(&source.parts())?;
    validate(&[request])?;
    if text.trim().is_empty() || text.len() > 4096 || text.contains('\0') {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate_revision(id: &str, revision: u32) -> Result<()> {
    validate(&[id])?;
    if revision == 0 {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate_search(reader: &Key, query: &str, limit: u8) -> Result<()> {
    validate(&reader.parts())?;
    validate(&[query])?;
    if !(1..=20).contains(&limit) {
        return Err(Error::Invalid);
    }
    Ok(())
}
