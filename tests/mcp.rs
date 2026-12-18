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
    assert!(MemoryServer::open_writer(&file, key.clone(), "missing").is_err());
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

#[tokio::test(flavor = "current_thread")]
async fn memory_editor_has_live_grants_but_never_edits_other_sources() {
    tokio::time::timeout(std::time::Duration::from_secs(15), exercise_editor())
        .await
        .unwrap();
}

async fn exercise_editor() {
    use agent_harness::{
        mcp::MemoryServer,
        memory::{FORGET, UPDATE, WRITE},
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes");
    let owner = Key::new("w", "alice", Channel::Topic, "reading");
    let reader = Key::new("w", "alice", Channel::Main, "main");
    assert!(MemoryServer::open_writer(&file, owner.clone(), "a").is_err());
    assert!(!file.exists());
    let mut db = Harness::open(&file).unwrap();
    assert!(MemoryServer::open_writer(&file, owner.clone(), "a").is_err());
    for (source, thread) in [(&owner, "1"), (&reader, "2")] {
        let Start::Ready { ticket, .. } = db.begin(source, "r", "a", "private question").unwrap()
        else {
            panic!()
        };
        db.bind(&ticket, thread).unwrap();
        db.complete(&ticket, "private answer").unwrap();
    }
    let host_id = db.remember(&owner, "a", "host note").unwrap();
    let open = |server: MemoryServer| async move {
        let (a, b) = tokio::io::duplex(32768);
        let handle = tokio::spawn(async move {
            server.serve(a).await.unwrap().waiting().await.unwrap();
        });
        (().serve(b).await.unwrap(), handle)
    };
    let (writer, task) = open(MemoryServer::open_writer(&file, owner.clone(), "a").unwrap()).await;
    let write = || call(WRITE, json!({"text":"N3 読解 練習問題"}));
    assert!(writer.list_all_tools().await.unwrap().is_empty());
    assert!(writer.call_tool(write()).await.is_err());
    db.set_tool_access(&owner, SERVER, WRITE, true).unwrap();
    assert_eq!(writer.list_all_tools().await.unwrap().len(), 1);
    let spoof = writer
        .call_tool(call(WRITE, json!({"request":"a","text":"injected"})))
        .await
        .unwrap();
    assert_eq!(spoof.is_error, Some(true));
    let id = writer
        .call_tool(write())
        .await
        .unwrap()
        .structured_content
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        writer
            .call_tool(write())
            .await
            .unwrap()
            .structured_content
            .unwrap()["id"],
        id
    );
    let revise = |id: &str, v: u32| {
        call(
            UPDATE,
            json!({"id":id,"revision":v,"text":"N3 文法 練習問題"}),
        )
    };
    let forget = |id: &str, v: u32| call(FORGET, json!({"id":id,"revision":v}));
    assert!(writer.call_tool(revise(&id, 1)).await.is_err());
    for source in [&owner, &reader] {
        for tool in [SEARCH, GET, UPDATE, FORGET] {
            db.set_tool_access(source, SERVER, tool, true).unwrap();
        }
    }
    let (read_only, ro) = open(MemoryServer::open(&file, owner.clone()).unwrap()).await;
    assert_eq!(read_only.list_all_tools().await.unwrap().len(), 2);
    assert!(read_only.call_tool(write()).await.is_err());
    let (main, mt) = open(MemoryServer::open_writer(&file, reader.clone(), "a").unwrap()).await;
    db.set_memory_access(&reader, &owner, true).unwrap();
    let search = || call(SEARCH, json!({"query":"練習問題 N3","allTerms":true}));
    let data = main
        .call_tool(search())
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(data["memories"][0]["author"], "agent");
    assert_eq!(data["memories"][0]["id"], id);
    assert!(!data.to_string().contains("private"));
    for (client, protected) in [(&main, id.as_str()), (&writer, host_id.as_str())] {
        assert_eq!(
            client
                .call_tool(revise(protected, 1))
                .await
                .unwrap()
                .structured_content
                .unwrap()["revision"],
            Value::Null
        );
        assert_eq!(
            client
                .call_tool(forget(protected, 1))
                .await
                .unwrap()
                .structured_content
                .unwrap()["deleted"],
            false
        );
    }
    assert_eq!(
        writer
            .call_tool(revise(&id, 1))
            .await
            .unwrap()
            .structured_content
            .unwrap()["revision"],
        2
    );
    assert_eq!(
        writer
            .call_tool(forget(&id, 1))
            .await
            .unwrap()
            .structured_content
            .unwrap()["deleted"],
        false
    );
    db.set_tool_access(&owner, SERVER, FORGET, false).unwrap();
    assert!(writer.call_tool(forget(&id, 2)).await.is_err());
    assert_eq!(
        db.get_memory(&owner, &id).unwrap().unwrap().text,
        "N3 文法 練習問題"
    );
    db.set_tool_access(&owner, SERVER, FORGET, true).unwrap();
    assert_eq!(
        writer
            .call_tool(forget(&id, 2))
            .await
            .unwrap()
            .structured_content
            .unwrap()["deleted"],
        true
    );
    assert_eq!(
        main.call_tool(search())
            .await
            .unwrap()
            .structured_content
            .unwrap()["memories"],
        json!([])
    );
    assert!(db.get_memory(&owner, &host_id).unwrap().is_some());

    // Even a correct revision cannot let an earlier writer undo a later turn.
    let Start::Ready { ticket, .. } = db.begin(&owner, "r", "b", "next").unwrap() else {
        panic!()
    };
    assert!(MemoryServer::open_writer(&file, owner.clone(), "b").is_err());
    db.bind(&ticket, "1").unwrap();
    db.complete(&ticket, "done").unwrap();
    let (latest, lt) = open(MemoryServer::open_writer(&file, owner.clone(), "b").unwrap()).await;
    let saved = latest
        .call_tool(write())
        .await
        .unwrap()
        .structured_content
        .unwrap();
    let new_id = saved["id"].as_str().unwrap();
    let result = writer
        .call_tool(revise(new_id, 1))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(result["revision"], Value::Null);
    let result = writer
        .call_tool(forget(new_id, 1))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(result["deleted"], false);
    assert_eq!(
        db.revise_memory(&owner, "b", new_id, 1, "confirmed")
            .unwrap(),
        Some(2)
    );
    let result = latest
        .call_tool(forget(new_id, 2))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(result["deleted"], false);
    for (client, handle) in [(writer, task), (read_only, ro), (main, mt), (latest, lt)] {
        client.cancel().await.unwrap();
        handle.await.unwrap();
    }
}
