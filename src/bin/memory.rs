use agent_harness::{Channel, Key, mcp::MemoryServer};
use rmcp::ServiceExt;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [path, workspace, principal, channel, name, rest @ ..] = args.as_slice() else {
        return Err("usage: agent-harness-memory DB WORKSPACE PRINCIPAL main|topic NAME [--write-from COMPLETED_REQUEST]".into());
    };
    let channel = match channel.as_str() {
        "main" => Channel::Main,
        "topic" => Channel::Topic,
        _ => return Err("invalid conversation channel".into()),
    };
    let key = Key::new(workspace, principal, channel, name);
    let server = match rest {
        [] => MemoryServer::open(path, key)?,
        [flag, req] if flag == "--write-from" => MemoryServer::open_writer(path, key, req)?,
        _ => return Err("expected --write-from COMPLETED_REQUEST".into()),
    };
    server
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
