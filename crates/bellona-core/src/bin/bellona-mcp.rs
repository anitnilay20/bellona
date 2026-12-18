use anyhow::Result;
use bellona_core::{CoreEngine, McpServer, bridge_stdio_to_unix};
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut socket_path: Option<PathBuf> =
        std::env::var_os("BELLONA_MCP_SOCKET").map(PathBuf::from);
    let mut standalone = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => {
                if let Some(p) = args.next() {
                    socket_path = Some(PathBuf::from(p));
                }
            }
            "--standalone" => {
                standalone = true;
            }
            _ => {}
        }
    }

    if !standalone {
        let sock = socket_path.unwrap_or_else(|| PathBuf::from(".bellona/mcp.sock"));
        // A socket left by an app that quit without cleaning up doesn't answer.
        if sock.exists() && std::os::unix::net::UnixStream::connect(&sock).is_ok() {
            return bridge_stdio_to_unix(&sock).await;
        }
    }

    let repo_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let engine = Arc::new(CoreEngine::open_workspace(&repo_root)?);
    Arc::new(McpServer::new(engine)).serve_stdio().await
}
