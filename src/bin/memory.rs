use agent_harness::{Channel, Key, mcp::MemoryServer};
use rmcp::ServiceExt;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [path, workspace, principal, channel, name] = args.as_slice() else {
        return Err("usage: agent-harness-memory DB WORKSPACE PRINCIPAL main|topic NAME".into());
    };
    let channel = match channel.as_str() {
        "main" => Channel::Main,
        "topic" => Channel::Topic,
        _ => return Err("invalid conversation channel".into()),
    };
    let server = MemoryServer::open(path, Key::new(workspace, principal, channel, name))?;
    server
        .serve(rmcp::transport::stdio())
        .await?
        .waiting()
        .await?;
    Ok(())
}
