#![cfg(feature = "acp")]
use agent_harness::{
    Channel, Error, Harness, Key,
    acp::{AcpEngineConfig, AcpError, CancellationToken},
};
use std::{fs, path::Path, time::Duration};

fn config(dir: &Path) -> AcpEngineConfig {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let js = std::env::var_os("ACP_ENGINE_JS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            root.join("tests/fixtures/node_modules/@yitom/acp-client/dist/sidecar.cjs")
        });
    assert!(
        js.exists(),
        "Install the pinned ACP bridge first (see README)"
    );
    let mut cfg = AcpEngineConfig::new(dir);
    cfg.program = "node".into();
    cfg.args = vec![js.into()];
    cfg.engine_runtime = "custom".into();
    cfg.custom_command = Some("node".into());
    cfg.custom_args = vec![
        root.join("tests/fixtures/agent.mjs").display().to_string(),
        dir.display().to_string(),
    ];
    cfg.data_dir = Some(dir.join("engine"));
    cfg.handshake_timeout = Duration::from_secs(10);
    cfg.prompt_timeout = Duration::from_secs(10);
    cfg.inherit_stderr = false;
    cfg
}

#[test]
#[ignore = "requires Node and the published ACP sidecar, see README"]
fn resume_real_sidecar_and_reject_incomplete_turns() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    let cancel = CancellationToken::default();
    let path = dir.path().join("ledger.sqlite");
    let topic = Key::new("a", "b", Channel::Topic, "en/reading");
    let main = Key::new("a", "b", Channel::Main, "default");
    let mut h = Harness::open(&path).unwrap();
    assert_eq!(
        h.ask_acp(&topic, "local", "1", "one", &cfg, &cancel)
            .unwrap(),
        "one"
    );
    drop(h);
    let mut h = Harness::open(&path).unwrap();
    assert_eq!(
        h.ask_acp(&topic, "local", "2", "two", &cfg, &cancel)
            .unwrap(),
        "one|two"
    );
    assert_eq!(
        h.ask_acp(&topic, "local", "2", "two", &cfg, &cancel)
            .unwrap(),
        "one|two"
    );
    assert_eq!(
        h.ask_acp(&main, "local", "1", "main", &cfg, &cancel)
            .unwrap(),
        "main"
    );
    assert!(matches!(
        h.ask_acp(&main, "local", "2", "truncate", &cfg, &cancel),
        Err(AcpError::Incomplete(_))
    ));
    assert!(h.pending(&main).unwrap().unwrap().dispatched);
    assert_eq!(h.history(&main).unwrap().len(), 1);
    assert!(matches!(
        h.ask_acp(&main, "local", "2", "truncate", &cfg, &cancel),
        Err(AcpError::Ledger(Error::Pending))
    ));
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls.matches("session/prompt").count(), 4);
    assert_eq!(calls.matches("session/new").count(), 2);
    assert_eq!(calls.matches("session/load").count(), 2);
    assert!(!calls.contains("session/delete"));
}

#[test]
#[ignore = "requires Node and the published ACP sidecar, see README"]
fn missing_agent_memory_never_starts_a_replacement_thread() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    let key = Key::new("a", "b", Channel::Topic, "x");
    let mut db = Harness::open(":memory:").unwrap();
    let token = CancellationToken::default();
    db.ask_acp(&key, "local", "1", "one", &cfg, &token).unwrap();
    let original = dir
        .path()
        .join(fs::read_to_string(dir.path().join("latest")).unwrap());
    let backup = dir.path().join("disabled");
    fs::rename(&original, &backup).unwrap();
    assert!(db.ask_acp(&key, "local", "2", "two", &cfg, &token).is_err());
    assert!(db.pending(&key).unwrap().is_none());
    let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
    assert_eq!(calls.matches("session/new").count(), 1);
    assert_eq!(calls.matches("session/prompt").count(), 1);
    fs::rename(backup, original).unwrap();
    assert_eq!(
        db.ask_acp(&key, "local", "2", "two", &cfg, &token).unwrap(),
        "one|two"
    );
}

#[test]
fn pre_cancel_or_open_failure_releases_the_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let key = Key::new("a", "b", Channel::Main, "m");
    let mut db = Harness::open(":memory:").unwrap();
    let mut cfg = AcpEngineConfig::new(dir.path());
    cfg.program = dir.path().join("missing-program");
    cfg.engine_runtime = "custom".into();
    let token = CancellationToken::default();
    token.cancel();
    assert!(matches!(
        db.ask_acp(&key, "local", "1", "text", &cfg, &token),
        Err(AcpError::Cancelled)
    ));
    assert!(db.pending(&key).unwrap().is_none());
    assert!(matches!(
        db.ask_acp(
            &key,
            "local",
            "1",
            "text",
            &cfg,
            &CancellationToken::default()
        ),
        Err(AcpError::Engine(_))
    ));
    assert!(db.pending(&key).unwrap().is_none());
}
