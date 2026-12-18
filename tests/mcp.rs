#![cfg(feature = "mcp-interop")]
use agent_harness::{
    Channel, Harness, Key, Start,
    memory::{GET, SEARCH, SERVER},
};
use rmcp::{ServiceExt, model::CallToolRequestParams};
use serde_json::{Value, json};

fn call(name: &'static str, args: Value) -> CallToolRequestParams {
    CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone())
}

#[tokio::test(flavor = "current_thread")]
async fn official_client_enforces_live_grants_for_listing_and_direct_calls() {
    tokio::time::timeout(std::time::Duration::from_secs(15), check_permissions(false))
        .await
        .unwrap();
}

#[cfg(feature = "stdio-interop")]
#[tokio::test(flavor = "current_thread")]
async fn optional_stdio_service_enforces_the_same_grants() {
    tokio::time::timeout(std::time::Duration::from_secs(15), check_permissions(true))
        .await
        .unwrap();
}

async fn check_permissions(stdio: bool) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("memory.sqlite");
    let mut db = Harness::open(&file).unwrap();
    let main = Key::new("org", "alice", Channel::Main, "default");
    let source = Key::new("org", "alice", Channel::Topic, "reading");
    let Start::Ready { ticket, .. } = db.begin(&source, "r", "req", "sensitive question").unwrap()
    else {
        panic!()
    };
    db.bind(&ticket, "thread").unwrap();
    db.complete(&ticket, "sensitive reply").unwrap();
    let id = db.remember(&source, "req", "practice reading").unwrap();
    let (client, service) = if stdio {
        #[cfg(feature = "stdio-interop")]
        {
            let mut child =
                tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-harness-memory"))
                    .arg(&file)
                    .args(["org", "alice", "main", "default"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .unwrap();
            let pipes = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
            let client = ().serve(pipes).await.unwrap();
            let service = tokio::spawn(async move {
                assert!(child.wait().await.unwrap().success());
            });
            (client, service)
        }
        #[cfg(not(feature = "stdio-interop"))]
        unreachable!()
    } else {
        let (server_pipe, client_pipe) = tokio::io::duplex(16384);
        let server = agent_harness::mcp::MemoryServer::open(&file, main.clone()).unwrap();
        let service = tokio::spawn(async move {
            server
                .serve(server_pipe)
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        (().serve(client_pipe).await.unwrap(), service)
    };
    let search = || call(SEARCH, json!({"query":"reading"}));
    let get = || call(GET, json!({"id":id}));
    assert!(client.list_all_tools().await.unwrap().is_empty());
    assert!(client.call_tool(search()).await.is_err());
    db.set_tool_access(&main, SERVER, SEARCH, true).unwrap();
    let tools = client.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, SEARCH);
    assert!(client.call_tool(get()).await.is_err());
    assert_eq!(
        client
            .call_tool(search())
            .await
            .unwrap()
            .structured_content
            .unwrap()["memories"],
        json!([])
    );
    db.set_memory_access(&main, &source, true).unwrap();
    let result = client.call_tool(search()).await.unwrap();
    let data = result.structured_content.unwrap();
    assert_eq!(data["memories"][0]["id"], id);
    assert_eq!(data["memories"][0]["request"], "req");
    assert!(!data.to_string().contains("sensitive"));
    let spoof = call(SEARCH, json!({"query":"reading","principal":"bob"}));
    // rmcp returns parameter validation failures as MCP tool errors.
    let rejected = client.call_tool(spoof).await.unwrap();
    assert_eq!(rejected.is_error, Some(true));
    assert!(rejected.structured_content.is_none());
    assert!(
        !serde_json::to_string(&rejected)
            .unwrap()
            .contains("practice reading")
    );
    assert!(
        client
            .call_tool(call("remember", json!({"text":"evil"})))
            .await
            .is_err()
    );
    db.set_tool_access(&main, SERVER, GET, true).unwrap();
    assert_eq!(
        client
            .call_tool(get())
            .await
            .unwrap()
            .structured_content
            .unwrap()["memory"]["text"],
        "practice reading"
    );
    db.set_memory_access(&main, &source, false).unwrap();
    assert_eq!(
        client
            .call_tool(get())
            .await
            .unwrap()
            .structured_content
            .unwrap()["memory"],
        Value::Null
    );
    db.set_tool_access(&main, SERVER, SEARCH, false).unwrap();
    assert!(client.call_tool(search()).await.is_err());
    client.cancel().await.unwrap();
    service.await.unwrap();
}

#[test]
fn server_cannot_create_or_migrate_a_database() {
    use agent_harness::mcp::MemoryServer;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("previous.sqlite");
    let key = Key::new("org", "user", Channel::Main, "main");
    assert!(MemoryServer::open(&file, key.clone()).is_err());
    assert!(!file.exists());
    let old = rusqlite::Connection::open(&file).unwrap();
    old.execute_batch(include_str!("../src/migrations/001.sql"))
        .unwrap();
    old.execute_batch(include_str!("../src/migrations/002.sql"))
        .unwrap();
    assert!(MemoryServer::open(&file, key.clone()).is_err());
    assert_eq!(
        old.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
            .unwrap(),
        2
    );
    drop(old);
    let mut upgraded = Harness::open(&file).unwrap();
    upgraded
        .set_tool_access(&key, SERVER, SEARCH, true)
        .unwrap();
    assert!(upgraded.search_memory(&key, "test", 1).unwrap().is_empty());
    assert!(MemoryServer::open(&file, key).is_ok());
}
