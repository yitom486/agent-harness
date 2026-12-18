//! Exercise dispatch without SQLite, ACP, Node, or an external model.
use agent_harness::{
    Channel, Claim, Error, Harness, Key, Result, Start, Ticket,
    ports::{ExecutionStore, Runtime, RuntimeError, Session},
};
use std::cell::RefCell;
use std::rc::Rc;

type Log = Rc<RefCell<Vec<&'static str>>>;

struct Store(Log);
impl ExecutionStore for Store {
    fn begin(
        &mut self,
        _: &Key,
        _: &str,
        request: &str,
        _: &str,
        _: &[agent_harness::Image],
    ) -> Result<Start> {
        self.0.borrow_mut().push("reserve");
        if request == "cached" {
            return Ok(Start::Replay {
                output: "cached answer".into(),
            });
        }
        Ok(Start::Ready {
            ticket: Ticket::from_token("token".into()),
            resume: Some("existing".into()),
        })
    }

    fn claim_next(&mut self, _: &Key, _: &str) -> Result<Option<Claim>> {
        Ok(None)
    }

    fn bind(&mut self, _: &Ticket, id: &str) -> Result<()> {
        if id != "existing" {
            return Err(Error::ThreadMismatch);
        }
        self.0.borrow_mut().push("bind");
        Ok(())
    }

    fn complete(&mut self, _: &Ticket, _: &str) -> Result<()> {
        self.0.borrow_mut().push("commit");
        Ok(())
    }

    fn cancel_open(&mut self, _: &Ticket) -> Result<()> {
        self.0.borrow_mut().push("release");
        Ok(())
    }

    fn confirm_cancel(&mut self, _: &Ticket) -> Result<()> {
        self.0.borrow_mut().push("cancel");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Failure {
    Storage,
    Open,
    WrongThread,
    Disconnected,
    Cancelled,
    Close,
}

impl From<Error> for Failure {
    fn from(_: Error) -> Self {
        Self::Storage
    }
}

impl RuntimeError for Failure {
    fn is_cancelled(&self) -> bool {
        *self == Self::Cancelled
    }
}

#[derive(Clone)]
struct Engine(Log, Option<Failure>);
impl Runtime for Engine {
    type Error = Failure;
    type Session = Self;
    fn profile(&self) -> &str {
        "test"
    }

    fn check_cancelled(&self) -> std::result::Result<(), Failure> {
        Ok(())
    }

    fn open(&self, resume: Option<&str>) -> std::result::Result<Self, Failure> {
        self.0.borrow_mut().push("open");
        assert_eq!(resume, Some("existing"));
        if self.1 == Some(Failure::Open) {
            return Err(Failure::Open);
        }
        Ok(self.clone())
    }
}

impl Session for Engine {
    type Error = Failure;
    fn id(&self) -> &str {
        if self.1 == Some(Failure::WrongThread) {
            "wrong"
        } else {
            "existing"
        }
    }

    fn run(&mut self, input: &str) -> std::result::Result<String, Failure> {
        assert_eq!(input, "question");
        self.0.borrow_mut().push("send");
        match self.1 {
            Some(e @ (Failure::Disconnected | Failure::Cancelled)) => Err(e),
            _ => Ok("answer".into()),
        }
    }

    fn close(self) -> std::result::Result<(), Failure> {
        self.0.borrow_mut().push("close");
        if self.1 == Some(Failure::Close) {
            return Err(Failure::Close);
        }
        Ok(())
    }
}

#[test]
fn execution_order_is_independent_of_storage_and_transport() {
    let key = Key::new("app", "p", Channel::Main, "default");
    for (failure, expected) in [
        (None, "reserve open bind send close commit"),
        (Some(Failure::Open), "reserve open release"),
        (Some(Failure::WrongThread), "reserve open close release"),
        (Some(Failure::Disconnected), "reserve open bind send close"),
        (
            Some(Failure::Cancelled),
            "reserve open bind send close cancel",
        ),
        (Some(Failure::Close), "reserve open bind send close"),
    ] {
        let log = Log::default();
        let mut app = Harness::with_store(Store(log.clone()));
        let engine = Engine(log.clone(), failure);
        let answer = app.ask(&key, "request", "question", &engine);
        match failure {
            None => assert_eq!(answer.unwrap(), "answer"),
            Some(Failure::WrongThread) => assert_eq!(answer.unwrap_err(), Failure::Storage),
            Some(error) => assert_eq!(answer.unwrap_err(), error),
        }
        assert_eq!(log.borrow().join(" "), expected);
        log.borrow_mut().clear();
        assert_eq!(
            app.ask(&key, "cached", "question", &engine).unwrap(),
            "cached answer"
        );
        assert_eq!(*log.borrow(), ["reserve"]);
        assert!(app.run_next(&key, &engine).unwrap().is_none());
        assert_eq!(*log.borrow(), ["reserve"]);
    }
}

#[test]
fn invalid_requests_do_not_reach_adapters() {
    let key = Key::new("app", "p", Channel::Main, "default");
    let log = Log::default();
    let mut app = Harness::with_store(Store(log.clone()));
    let engine = Engine(log.clone(), None);
    assert!(matches!(
        app.begin(&key, "test", "", "question"),
        Err(Error::Invalid)
    ));
    assert!(app.ask(&key, "request", " ", &engine).is_err());
    assert!(log.borrow().is_empty());
}

#[cfg(feature = "sqlite")]
#[test]
fn reopening_blocks_ambiguous_sends_until_reconciliation() {
    use agent_harness::State;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ledger.db");
    let key = Key::new("app", "p", Channel::Topic, "reading");
    let log = Log::default();
    let mut app = Harness::open(&path).unwrap();
    let Start::Ready { ticket, .. } = app.begin(&key, "test", "seed", "first").unwrap() else {
        panic!("new conversation")
    };
    app.bind(&ticket, "existing").unwrap();
    app.complete(&ticket, "first reply").unwrap();
    for request in ["a", "b"] {
        app.enqueue(&key, "test", request, "question").unwrap();
    }
    let disconnected = Engine(log.clone(), Some(Failure::Disconnected));
    assert_eq!(
        app.run_next(&key, &disconnected).unwrap_err(),
        Failure::Disconnected
    );
    drop(app);

    let mut app = Harness::open(&path).unwrap();
    let engine = Engine(log.clone(), None);
    assert_eq!(app.status(&key, "a").unwrap(), Some(State::Sent));
    assert_eq!(app.status(&key, "b").unwrap(), Some(State::Queued));
    assert!(matches!(app.claim_next(&key, "test"), Err(Error::Pending)));
    assert!(app.ask(&key, "a", "question", &engine).is_err());
    assert!(app.run_next(&key, &engine).is_err());
    assert_eq!(*log.borrow(), ["open", "send", "close"]);

    // The host has recovered the original response from the remote system.
    let pending = app.pending(&key).unwrap().unwrap();
    app.complete(&pending.ticket, "recovered").unwrap();
    assert_eq!(
        app.ask(&key, "a", "question", &engine).unwrap(),
        "recovered"
    );
    assert_eq!(app.run_next(&key, &engine).unwrap().unwrap().request, "b");
    assert_eq!(
        *log.borrow(),
        ["open", "send", "close", "open", "send", "close"]
    );
}
