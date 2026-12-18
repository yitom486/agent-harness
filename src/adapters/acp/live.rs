//! One host channel per invocation. Permission responses never cross channels.
use super::{AcpEnginePrompt, CancellationToken};
use agentpools::{StreamEvent, StreamSender, stream_channel};
use agentpools_acp_engine::AcpEnginePermissionHandler;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

struct Pending {
    id: String,
    send: SyncSender<Option<String>>,
    deadline: Instant,
    cancel: CancellationToken,
}

type Slot = Arc<Mutex<Option<Pending>>>;

/// Consumed by one ask or queue claim. Zero timeout disables permission requests.
pub struct Interaction {
    events: SyncSender<Value>,
    slot: Slot,
    timeout: Duration,
    automatic: bool,
}

impl Interaction {
    /// Opt in for this invocation only. Warnings and questions still require a host.
    pub fn with_auto_approval(mut self, enabled: bool) -> Self {
        self.automatic = enabled;
        self
    }
}

/// The host owns this end. Read concurrently while the turn is running.
pub struct Events {
    receiver: Mutex<Receiver<Value>>,
    slot: Slot,
}

pub fn interaction(timeout: Duration) -> (Interaction, Events) {
    let (events, receiver) = mpsc::sync_channel(512);
    let slot = Slot::default();
    (
        Interaction {
            events,
            slot: slot.clone(),
            automatic: false,
            timeout,
        },
        Events {
            receiver: Mutex::new(receiver),
            slot,
        },
    )
}

impl Events {
    pub fn recv_timeout(&self, wait: Duration) -> Result<Value, RecvTimeoutError> {
        self.receiver.lock().unwrap().recv_timeout(wait)
    }
    pub fn respond(&self, id: &str, option: Option<String>) -> bool {
        let mut slot = self.slot.lock().unwrap();
        let Some(pending) = slot.as_ref() else {
            return false;
        };
        if pending.id != id || pending.cancel.is_cancelled() || Instant::now() >= pending.deadline {
            return false;
        }
        slot.take().unwrap().send.try_send(option).is_ok()
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.slot.lock().unwrap().take();
    }
}

pub(super) struct Gate {
    key: crate::Key,
    live: Option<Arc<Interaction>>,
    automatic: bool,
    cancel: CancellationToken,
    active: Mutex<Option<Active>>,
}

struct Active {
    session: String,
    sender: Option<StreamSender>,
    deadline: Instant,
}

impl Gate {
    pub(super) fn new(
        live: Option<Arc<Interaction>>,
        automatic: bool,
        cancel: CancellationToken,
        key: crate::Key,
    ) -> Self {
        Self {
            key,
            automatic: automatic || live.as_ref().is_some_and(|v| v.automatic),
            live,
            cancel,
            active: Mutex::new(None),
        }
    }
    pub(super) fn run<T>(
        &self,
        session: &str,
        request: &str,
        timeout: Duration,
        prompt: AcpEnginePrompt,
        execute: impl FnOnce(AcpEnginePrompt) -> T,
    ) -> T {
        let (sender, receiver) = stream_channel(64);
        *self.active.lock().unwrap() = Some(Active {
            session: session.into(),
            sender: self.live.as_ref().map(|_| sender.clone()),
            deadline: Instant::now()
                .checked_add(timeout)
                .unwrap_or_else(Instant::now),
        });
        std::thread::scope(|scope| {
            // Drop the final sender before joining, even during unwinding.
            struct Reset<'a>(&'a Gate);
            impl Drop for Reset<'_> {
                fn drop(&mut self) {
                    self.0.active.lock().unwrap().take();
                }
            }
            let _reset = Reset(self);
            if self.live.is_none() {
                return execute(prompt);
            }
            scope.spawn(move || {
                for event in receiver {
                    if event.kind == "thought_delta" {
                        continue;
                    }
                    let data = event
                        .data_json
                        .and_then(|v| serde_json::from_str::<Value>(&v).ok());
                    let item = json!({
                        "request": request, "kind": event.kind, "atMs": event.at_ms,
                        "text": event.text, "detail": event.detail, "data": data
                    });
                    if !self.publish(item) {
                        self.cancel.cancel();
                        break;
                    }
                }
            });
            execute(prompt.with_stream(sender))
        })
    }

    // Absorb brief bursts but never block a cancelled turn behind a stalled UI.
    fn publish(&self, mut item: Value) -> bool {
        let Some(live) = &self.live else { return false };
        let start = Instant::now();
        loop {
            match live.events.try_send(item) {
                Ok(()) => return true,
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(value)) => item = value,
            }
            if self.cancel.is_cancelled() || start.elapsed() >= Duration::from_secs(1) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn ask(&self, params: &Value) -> Option<String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.cancel.is_cancelled() {
            return None;
        }
        let (sender, deadline) = {
            let active = self.active.lock().unwrap();
            let active = active.as_ref()?;
            if params.get("sessionId")?.as_str()? != active.session
                || params
                    .pointer("/params/sessionId")
                    .is_some_and(|v| v != &active.session)
            {
                return None;
            }
            (active.sender.clone(), active.deadline)
        };
        let mut options = Vec::new();
        for option in params.get("options")?.as_array()? {
            let id = option.get("optionId")?.as_str()?;
            if id.trim().is_empty() || options.iter().any(|o: &&Value| o["optionId"] == id) {
                return None;
            }
            options.push(option);
        }
        // Do not silently expand a one-time decision into a persistent grant.
        options.retain(|o| matches!(o["kind"].as_str(), Some("allow_once" | "reject_once")));
        if options.is_empty() {
            return None;
        }
        if Instant::now() >= deadline {
            return None;
        }
        let ordinary = |p: &Value| {
            (p.get("kind").is_none() || p["kind"] == "permission")
                && (p.get("nonAutoApprovable").is_none() || p["nonAutoApprovable"] == false)
                && p["securityWarning"].is_null()
        };
        if self.automatic
            && ordinary(params)
            && ordinary(&params["params"])
            && ["toolCallId", "id", "name"].iter().any(|field| {
                params["toolCall"][*field]
                    .as_str()
                    .is_some_and(|v| !v.trim().is_empty())
            })
        {
            let mut grants = options.iter().filter(|o| o["kind"] == "allow_once");
            if let (Some(grant), None) = (grants.next(), grants.next()) {
                return grant["optionId"].as_str().map(str::to_owned);
            }
        }
        let live = self.live.as_ref()?;
        let sender = sender?;
        if live.timeout.is_zero() {
            return None;
        }
        let deadline = deadline.min(Instant::now().checked_add(live.timeout)?);
        let id = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
        let (send, rx) = mpsc::sync_channel(1);
        *live.slot.lock().unwrap() = Some(Pending {
            id: id.clone(),
            send,
            deadline,
            cancel: self.cancel.clone(),
        });
        let mut event = StreamEvent::new("permission", None);
        let payload = json!({
            "id":id, "key": self.key, "kind":params["kind"], "toolCall":params["toolCall"], "options":options,
            "nonAutoApprovable":params["nonAutoApprovable"], "securityWarning":params["securityWarning"]
        });
        event.data_json = Some(payload.to_string());
        let choice = if sender.emit(event) {
            loop {
                if self.cancel.is_cancelled() || Instant::now() >= deadline {
                    break None;
                }
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20));
                match rx.recv_timeout(wait) {
                    Ok(answer) => break answer,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break None,
                }
            }
        } else {
            None
        };
        live.slot.lock().unwrap().take();
        choice.filter(|option| {
            !self.cancel.is_cancelled()
                && Instant::now() < deadline
                && options.iter().any(|o| o["optionId"] == *option)
        })
    }
}

impl AcpEnginePermissionHandler for Gate {
    fn handle(&self, params: &Value) -> Value {
        match self.ask(params) {
            Some(id) => json!({"outcome":"selected","optionId":id}),
            None => json!({"outcome":"cancelled"}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Channel, Key};

    #[test]
    fn unattended_grants_are_scoped_and_unambiguous() {
        let gate = Gate::new(
            None,
            true,
            CancellationToken::default(),
            Key::new("w", "u", Channel::Topic, "read"),
        );
        let request = json!({
            "sessionId": "mine",
            "toolCall": {"toolCallId": "1", "title": "Read"},
            "options": [{"optionId": "yes", "kind": "allow_once"}]
        });
        let blocked = [
            json!({"sessionId": "other"}),
            json!({"toolCall": {}}),
            json!({"kind": "question"}),
            json!({"kind": "elicitation"}),
            json!({"nonAutoApprovable": true}),
            json!({"securityWarning": {}}),
            json!({"params": {"securityWarning": {}}}),
            json!({"options": [{"optionId": "yes", "kind": "allow_always"}]}),
            json!({"options": [
                {"optionId": "yes", "kind": "allow_once"},
                {"optionId": "other", "kind": "allow_once"}
            ]}),
            json!({"options": [
                {"optionId": "yes", "kind": "allow_once"},
                {"optionId": "yes", "kind": "reject_once"}
            ]}),
        ];
        assert_eq!(gate.handle(&request)["outcome"], "cancelled");
        gate.run(
            "mine",
            "one",
            Duration::from_secs(2),
            AcpEnginePrompt::text("hello"),
            |_| {
                assert_eq!(gate.handle(&request)["optionId"], "yes");
                for changes in blocked {
                    let mut altered = request.clone();
                    altered
                        .as_object_mut()
                        .unwrap()
                        .extend(changes.as_object().unwrap().clone());
                    assert_eq!(gate.handle(&altered)["outcome"], "cancelled");
                }
                gate.cancel.cancel();
                assert_eq!(gate.handle(&request)["outcome"], "cancelled");
            },
        );
    }

    #[test]
    fn mismatched_sessions_and_permanent_grants_never_reach_host() {
        let (live, events) = interaction(Duration::from_millis(500));
        let gate = Gate::new(
            Some(Arc::new(live)),
            false,
            CancellationToken::default(),
            Key::new("w", "u", Channel::Topic, "read"),
        );
        gate.run("mine","one",Duration::from_secs(1),AcpEnginePrompt::text("hello"),|_|{
            for (session,kind) in [("other","allow_once"),("mine","allow_always")]{
                assert_eq!(gate.handle(&json!({"sessionId":session,"options":[{"optionId":"x","kind":kind}]}))["outcome"],"cancelled");
            }
            assert_eq!(gate.handle(&json!({"sessionId":"mine","options":[{"optionId":"x","kind":"reject_once"},{"optionId":"x","kind":"allow_once"}]}))["outcome"],"cancelled");
        });
        assert!(events.recv_timeout(Duration::ZERO).is_err());
    }

    #[test]
    fn abort_invalidates_pending_approval_and_unblocks_dispatch() {
        let (live, events) = interaction(Duration::from_secs(5));
        let cancel = CancellationToken::default();
        let gate = Gate::new(
            Some(Arc::new(live)),
            false,
            cancel.clone(),
            Key::new("w", "u", Channel::Topic, "read"),
        );
        std::thread::scope(|scope| {
            let work=scope.spawn(||gate.run("mine","one",Duration::from_secs(5),AcpEnginePrompt::text("hello"),|_|{
                gate.handle(&json!({"sessionId":"mine","options":[{"optionId":"x","kind":"allow_once"}]}))
            }));
            let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(event["kind"], "permission");
            let id = event["data"]["id"].as_str().unwrap();
            assert!(!events.respond("wrong", Some("x".into())));
            cancel.cancel();
            assert!(!events.respond(id, Some("x".into())));
            assert_eq!(work.join().unwrap()["outcome"], "cancelled");
            assert!(!events.respond(id, Some("x".into())));
        });
    }
}
