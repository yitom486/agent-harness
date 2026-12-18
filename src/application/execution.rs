//! Direct and queued calls share exactly one dispatch and recovery protocol.
use super::Harness;
use crate::{
    Claim, Key, Start, Ticket, Turn,
    ports::{ExecutionStore, Runtime, RuntimeError, Session},
};

impl<S: ExecutionStore> Harness<S> {
    pub fn ask<R: Runtime>(
        &mut self,
        key: &Key,
        request: &str,
        input: &str,
        runtime: &R,
    ) -> Result<String, R::Error> {
        self.ask_observed(key, request, input, runtime)
            .map(|(answer, _)| answer)
    }

    pub(crate) fn ask_observed<R: Runtime>(
        &mut self,
        key: &Key,
        request: &str,
        input: &str,
        runtime: &R,
    ) -> Result<(String, &'static str), R::Error> {
        runtime.check_cancelled()?;
        let claim = match self.begin(key, runtime.profile(), request, input)? {
            Start::Replay { output } => return Ok((output, "replayed")),
            Start::Ready { ticket, resume } => Claim {
                ticket,
                resume,
                request: request.into(),
                input: input.into(),
            },
        };
        Ok((self.dispatch(claim, runtime)?.output, "completed"))
    }

    pub fn run_next<R: Runtime>(
        &mut self,
        key: &Key,
        runtime: &R,
    ) -> Result<Option<Turn>, R::Error> {
        runtime.check_cancelled()?;
        self.claim_next(key, runtime.profile())?
            .map(|claim| self.dispatch(claim, runtime))
            .transpose()
    }

    fn release_unsent<E: RuntimeError>(&mut self, ticket: &Ticket, error: E) -> Result<Turn, E> {
        if error.is_cancelled() {
            self.confirm_cancel(ticket)?;
        } else {
            self.cancel_open(ticket)?;
        }
        Err(error)
    }

    fn dispatch<R: Runtime>(&mut self, claim: Claim, runtime: &R) -> Result<Turn, R::Error> {
        let Claim {
            ticket,
            resume,
            request,
            input,
        } = claim;
        let mut session = match runtime.open(resume.as_deref()) {
            Ok(session) => session,
            Err(error) => return self.release_unsent(&ticket, error),
        };
        if let Err(error) = runtime.check_cancelled() {
            session.close()?;
            return self.release_unsent(&ticket, error);
        }
        if let Err(error) = self.bind(&ticket, session.id()) {
            session.close()?;
            self.cancel_open(&ticket)?;
            return Err(error.into());
        }
        let response = session.run(&input);
        // A failed close or ambiguous send must leave the sent receipt pending.
        session.close()?;
        let output = match response {
            Ok(output) => output,
            Err(error) => {
                if error.is_cancelled() {
                    self.confirm_cancel(&ticket)?;
                }
                return Err(error);
            }
        };
        self.complete(&ticket, &output)?;
        Ok(Turn {
            request,
            input,
            output,
        })
    }
}
