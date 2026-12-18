//! Session controls for an existing, host-owned ACP connection.
//! Never obtain the session ID, capabilities or registered tool list from the command.
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Operation {
    Capabilities,
    Commands,
    Quota,
    Cancel,
    Steer {
        text: String,
    },
    Fork {
        checkpoint: Option<String>,
    },
    Rewind {
        num_turns: Option<u32>,
        before_turn_id: Option<String>,
        dry_run: Option<bool>,
    },
    RewindFiles {
        user_message_id: String,
        dry_run: bool,
    },
    Compact {
        instructions: Option<String>,
    },
    Command {
        name: String,
        args: Option<String>,
    },
    SetMode {
        mode_id: String,
    },
    SetConfig {
        config_id: String,
        value: Value,
    },
    SetPermissions {
        mode: String,
    },
    SetTrust {
        rules: Vec<Rule>,
    },
}

#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rule {
    server_name: String,
    tools: Vec<String>,
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 65536 && !s.contains('\0')
}
fn listed(list: &Value, key: &str, id: &str) -> bool {
    text(id)
        && list
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v[key] == id))
}

/// Produce an allowlisted sidecar call from a trusted session snapshot and a host decision.
/// Only the caller's live connection may execute it. No transport, fallback or retry is started.
pub fn plan(state: &Value, input: Value) -> Result<Value, &'static str> {
    let session = state["sessionId"]
        .as_str()
        .filter(|s| text(s))
        .ok_or("missing active session")?;
    let controls = &state["controls"];
    let active = match state.get("active") {
        Some(Value::Bool(b)) => *b,
        None => false,
        _ => return Err("invalid session state"),
    };
    let cmd: Operation = serde_json::from_value(input).map_err(|_| "invalid session operation")?;
    let (method, mut params) = match cmd {
        Operation::Capabilities => ("session/capabilities", json!({})),
        Operation::Commands => ("session/commands", json!({})),
        Operation::Quota => ("session/quota", json!({})),
        Operation::Cancel if active => ("session/cancel", json!({})),
        Operation::Steer { text: s } if active && controls["steering"] == "inject" && text(&s) => {
            ("session/steer", json!({"promptText":s}))
        }
        Operation::SetPermissions { mode }
            if matches!(mode.as_str(), "manual" | "session" | "auto") =>
        {
            (
                "session/set_permission_mode",
                json!({"permissionMode":mode}),
            )
        }
        Operation::SetTrust { rules } => {
            if rules.len() > 128 {
                return Err("too many trust rules");
            }
            for rule in &rules {
                if !text(&rule.server_name)
                    || rule.tools.is_empty()
                    || rule.tools.len() > 128
                    || !rule.tools.iter().all(|tool| {
                        text(tool)
                            && tool != "*"
                            && state["registeredTools"].as_array().is_some_and(|servers| {
                                servers.iter().any(|s| {
                                    s["serverName"] == rule.server_name
                                        && s["tools"]
                                            .as_array()
                                            .is_some_and(|names| names.iter().any(|n| n == tool))
                                })
                            })
                    })
                {
                    return Err("tool is not registered for this session");
                }
            }
            (
                "session/set_trusted_mcp_tools",
                json!({"trustedMcpTools":rules}),
            )
        }
        _ if active => return Err("operation unavailable during a turn"),
        Operation::SetMode { mode_id }
            if listed(&state["modes"]["availableModes"], "id", &mode_id) =>
        {
            ("session/set_mode", json!({"modeId":mode_id}))
        }
        Operation::SetConfig { config_id, value }
            if text(&config_id) && (value.is_boolean() || value.as_str().is_some_and(text)) =>
        {
            (
                "session/set_config",
                json!({"configId":config_id,"value":value}),
            )
        }
        Operation::Command { name, args }
            if listed(&state["availableCommands"], "name", &name)
                && !name.contains(char::is_whitespace)
                && !name.starts_with('/') =>
        {
            let mut prompt = format!("/{name}");
            if let Some(a) = args {
                if !text(&a) || a.contains(['\r', '\n']) {
                    return Err("invalid command arguments");
                }
                prompt.push(' ');
                prompt.push_str(&a);
            }
            ("session/prompt", json!({"promptText":prompt}))
        }
        Operation::Fork { checkpoint }
            if matches!(controls["fork"].as_str(), Some("tip" | "checkpoint")) =>
        {
            let mut args = json!({});
            if let Some(id) = checkpoint {
                if controls["fork"] != "checkpoint" || !text(&id) {
                    return Err("checkpoint unavailable");
                }
                let field = match controls["checkpoint"].as_str() {
                    Some("turn") => "lastTurnId",
                    Some("message") => "upToMessageId",
                    _ => return Err("unknown checkpoint dialect"),
                };
                args[field] = json!(id);
            }
            ("session/fork", args)
        }
        Operation::Compact { instructions }
            if matches!(controls["compact"].as_str(), Some("instructions" | "plain")) =>
        {
            let mut args = json!({});
            if let Some(s) = instructions {
                if !text(&s) || controls["compact"] != "instructions" {
                    return Err("compaction instructions unavailable");
                }
                args["instructions"] = json!(s);
            }
            ("session/compact", args)
        }
        Operation::Rewind {
            num_turns,
            before_turn_id,
            dry_run,
        } if controls["rewind"] == "conversation" => {
            let mut args = match (num_turns, before_turn_id) {
                (Some(n), None) if n > 0 => json!({"numTurns":n}),
                (None, Some(id)) if text(&id) => json!({"beforeTurnId":id}),
                _ => return Err("specify an unambiguous conversation boundary"),
            };
            args["dryRun"] = json!(dry_run.unwrap_or(false));
            ("session/rewind", args)
        }
        Operation::RewindFiles {
            user_message_id,
            dry_run,
        } if controls["rewind"] == "files" && text(&user_message_id) => (
            "session/rewind",
            json!({"userMessageId":user_message_id,"dryRun":dry_run}),
        ),
        _ => return Err("unsupported operation or invalid parameters"),
    };
    params["sessionId"] = json!(session);
    Ok(json!({"method":method,"params":params}))
}

/// The transport belongs to the host. Keep forked handles separate from the parent.
pub fn dispatch<T, E: From<&'static str>>(
    state: &Value,
    input: Value,
    send: impl FnOnce(&str, &Value) -> Result<T, E>,
) -> Result<T, E> {
    let request = plan(state, input)?;
    send(request["method"].as_str().unwrap(), &request["params"])
}
