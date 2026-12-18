//! Storage-independent input validation and use cases.
mod attempt;
mod execution;
mod memory;
mod scheduler;
mod workflow;

use crate::{
    Channel, Claim, Error, Key, Pending, Result, Start, State, Ticket, Turn, TurnCounts,
    Unfinished,
    ports::{ConversationStore, ExecutionStore},
    validate,
};

pub struct Harness<S> {
    store: S,
}

impl<S> Harness<S> {
    pub fn with_store(store: S) -> Self {
        Self { store }
    }
}

fn validate_request(
    key: &Key,
    profile: &str,
    request: &str,
    input: &str,
    images: &[crate::Image],
) -> Result<()> {
    validate(&key.parts())?;
    validate(&[profile, request])?;
    crate::image::validate_images(images)?;
    if input.trim().is_empty() && images.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl<S: ExecutionStore> Harness<S> {
    /// Reserve a direct turn, or replay its completed receipt.
    pub fn begin(&mut self, key: &Key, runtime: &str, request: &str, input: &str) -> Result<Start> {
        self.begin_with_images(key, runtime, request, input, &[])
    }

    pub fn begin_with_images(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
        images: &[crate::Image],
    ) -> Result<Start> {
        validate_request(key, runtime, request, input, images)?;
        self.store.begin(key, runtime, request, input, images)
    }

    /// Claim one queued request. Never take over a live or ambiguous dispatch by timeout.
    pub fn claim_next(&mut self, key: &Key, runtime: &str) -> Result<Option<Claim>> {
        validate(&key.parts())?;
        validate(&[runtime])?;
        self.store.claim_next(key, runtime)
    }

    pub fn bind(&mut self, ticket: &Ticket, thread: &str) -> Result<()> {
        validate(&[thread])?;
        self.store.bind(ticket, thread)
    }

    pub fn complete(&mut self, ticket: &Ticket, output: &str) -> Result<()> {
        if output.trim().is_empty() {
            return Err(Error::Invalid);
        }
        self.store.complete(ticket, output)
    }

    /// Release an unsent direct request or return a queued request to its position.
    pub fn cancel_open(&mut self, ticket: &Ticket) -> Result<()> {
        self.store.cancel_open(ticket)
    }

    /// The host must confirm termination and resource cleanup first.
    pub fn confirm_cancel(&mut self, ticket: &Ticket) -> Result<()> {
        self.store.confirm_cancel(ticket)
    }
}

impl<S: ConversationStore> Harness<S> {
    pub fn enqueue(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
    ) -> Result<State> {
        self.enqueue_with_images(key, runtime, request, input, &[])
    }

    pub fn enqueue_with_images(
        &mut self,
        key: &Key,
        runtime: &str,
        request: &str,
        input: &str,
        images: &[crate::Image],
    ) -> Result<State> {
        validate_request(key, runtime, request, input, images)?;
        self.store.enqueue(key, runtime, request, input, images)
    }

    pub fn pending(&self, key: &Key) -> Result<Option<Pending>> {
        validate(&key.parts())?;
        self.store.pending(key)
    }

    /// Host must first reconcile delivery and confirm the original execution stopped.
    pub fn abandon(&mut self, ticket: &Ticket) -> Result<()> {
        self.store.abandon(ticket)
    }

    pub fn cancel_queued(&mut self, key: &Key, request: &str) -> Result<()> {
        validate(&key.parts())?;
        validate(&[request])?;
        self.store.cancel_queued(key, request)
    }

    pub fn status(&self, key: &Key, request: &str) -> Result<Option<State>> {
        validate(&key.parts())?;
        validate(&[request])?;
        self.store.status(key, request)
    }

    pub fn unfinished(
        &self,
        workspace: &str,
        principal: &str,
        channel: Channel,
    ) -> Result<Vec<Unfinished>> {
        validate(&[workspace, principal])?;
        self.store.unfinished(workspace, principal, channel)
    }

    pub fn history(&self, key: &Key) -> Result<Vec<Turn>> {
        validate(&key.parts())?;
        self.store.history(key)
    }

    pub fn list(&self, workspace: &str, principal: &str, channel: Channel) -> Result<Vec<String>> {
        validate(&[workspace, principal])?;
        self.store.list(workspace, principal, channel)
    }

    pub fn turn_counts(&self, key: &Key) -> Result<TurnCounts> {
        validate(&key.parts())?;
        self.store.turn_counts(key)
    }
}
