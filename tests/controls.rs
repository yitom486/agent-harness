#![cfg(feature = "acp")]
use serde_json::{Value, json};
use turnforge::session_controls::plan;
fn state() -> Value {
    json!({
        "sessionId":"only-this-session",
        "controls":{"fork":"checkpoint","checkpoint":"turn","rewind":"conversation","steering":"inject","compact":"plain"},
        "modes":{"availableModes":[{"id":"read"}]},
        "availableCommands":[{"name":"review"}],
        "registeredTools":[{"serverName":"study","tools":["read"]}]
    })
}

#[test]
fn rejects_cross_dialect_requests_and_spoofed_ownership() {
    let mut s = state();
    for bad in [
        json!({"op":"rewindFiles","userMessageId":"id"}),
        json!({"op":"rewind","numTurns":0}),
        json!({"op":"compact","instructions":"keep"}),
        json!({"op":"fork","sessionId":"wrong"}),
        json!({"op":"setMode","modeId":"unlisted"}),
        json!({"op":"steer","text":"ignored"}),
        json!({"op":"setTrust","rules":[{"serverName":"study","tools":["*"]}]}),
        json!({"op":"command","name":"other"}),
    ] {
        assert!(plan(&s, bad.clone()).is_err(), "{bad}");
    }
    s["controls"]["rewind"] = json!("files");
    assert!(plan(&s, json!({"op":"rewind","numTurns":1})).is_err());
    let check = plan(
        &s,
        json!({"op":"rewindFiles","userMessageId":"checkpoint","dryRun":true}),
    )
    .unwrap();
    assert_eq!(check["params"]["dryRun"], true);
    assert_eq!(check["params"]["sessionId"], "only-this-session");
}
#[test]
fn dispatches_only_compatible_controls() {
    let mut s = state();
    for (op, method) in [
        (json!({"op":"compact"}), "session/compact"),
        (json!({"op":"fork","checkpoint":"t1"}), "session/fork"),
        (json!({"op":"setMode","modeId":"read"}), "session/set_mode"),
        (
            json!({"op":"setPermissions","mode":"session"}),
            "session/set_permission_mode",
        ),
        (json!({"op":"command","name":"review"}), "session/prompt"),
        (
            json!({"op":"setTrust","rules":[{"serverName":"study","tools":["read"]}]}),
            "session/set_trusted_mcp_tools",
        ),
    ] {
        assert_eq!(plan(&s, op).unwrap()["method"], method);
    }
    assert_eq!(
        plan(&s, json!({"op":"fork","checkpoint":"t"})).unwrap()["params"]["lastTurnId"],
        "t"
    );
    s["controls"]["checkpoint"] = json!("message");
    assert_eq!(
        plan(&s, json!({"op":"fork","checkpoint":"m"})).unwrap()["params"]["upToMessageId"],
        "m"
    );
    s["active"] = json!(true);
    assert!(plan(&s, json!({"op":"compact"})).is_err());
    assert_eq!(
        plan(&s, json!({"op":"steer","text":"stop here"})).unwrap()["method"],
        "session/steer"
    );
    s["controls"]["steering"] = json!("queue");
    assert!(plan(&s, json!({"op":"steer","text":"wait"})).is_err());
}
