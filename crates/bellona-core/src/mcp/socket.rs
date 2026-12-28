//! Serving over a Unix socket or stdio, and bridging stdio to the socket.

use super::*;

impl McpServer {
    /// Bind a Unix domain socket and serve newline-delimited JSON-RPC 2.0 MCP requests
    /// concurrently in the background until the returned `McpSocketHandle` is dropped.
    pub fn serve_unix_socket(
        self: Arc<Self>,
        socket_path: impl AsRef<Path>,
    ) -> Result<McpSocketHandle> {
        let path = socket_path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }

        let listener = UnixListener::bind(&path)?;
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let server = self.clone();
        let path_clone = path.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        break;
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let srv = server.clone();
                                tokio::spawn(async move {
                                    let _ = handle_unix_client(srv, stream).await;
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            let _ = std::fs::remove_file(&path_clone);
        });

        Ok(McpSocketHandle {
            socket_path: path,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Serve newline-delimited JSON-RPC 2.0 MCP requests over stdin/stdout.
    pub async fn serve_stdio(self: Arc<Self>) -> Result<()> {
        let stdin = BufReader::new(tokio::io::stdin());
        let mut stdout = tokio::io::stdout();
        let mut lines = stdin.lines();
        while let Some(line) = lines.next_line().await? {
            if let Some(resp) = self.handle_line(&line) {
                stdout.write_all(resp.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }
}

/// Handle for a running `McpServer` Unix socket listener. Stops the listener and removes
/// the socket file when dropped.
pub struct McpSocketHandle {
    pub socket_path: PathBuf,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl Drop for McpSocketHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

pub(super) async fn handle_unix_client(server: Arc<McpServer>, stream: UnixStream) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    // On a workers' socket, the bridge names its worker first.
    let mut worker = None;
    // Who is on the other end: as its bridge named it, and as its client calls itself.
    let mut label: Option<String> = None;
    let mut client: Option<String> = None;
    let mut caller: Option<String> = None;
    // A read-only caller (the orchestrator's answers) sees only read-only tools.
    let mut read_only = false;
    // One of Bellona's own agents sees its role's tools.
    let mut role = None;
    while let Some(line) = lines.next_line().await? {
        if !server.for_workers && is_read_only_hello(&line) {
            read_only = true;
            continue;
        }
        if !server.for_workers
            && let Some(who) = read_role_hello(&line)
        {
            role = Some(who);
            continue;
        }
        if server.for_workers
            && let Some(scope) = read_worker_hello(&line)
        {
            worker = Some(scope);
            continue;
        }
        if let Some(name) = read_caller_hello(&line) {
            label = Some(name);
            caller = caller_name(label.as_deref(), client.as_deref());
            continue;
        }
        if let Some(name) = client_name(&line) {
            client = Some(name);
            caller = caller_name(label.as_deref(), client.as_deref());
        }
        // Tool calls can wait on the user (a browser page, an IDE edit): off the reactor.
        let srv = server.clone();
        let scope = worker.clone();
        let who = caller.clone();
        let as_role = role.clone();
        let reply = tokio::task::spawn_blocking(move || {
            if let Some(as_role) = &as_role {
                srv.handle_line_role(&line, as_role, who.as_deref())
            } else if read_only {
                srv.handle_line_read_only(&line, who.as_deref())
            } else {
                srv.handle_line_from(&line, scope.as_ref(), who.as_deref())
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(resp) = reply {
            writer.write_all(resp.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Bridge stdin/stdout to a running Bellona MCP Unix socket so external CLI agents
/// (`claude`, `codex`, `gemini`) can connect via standard MCP stdio transport.
pub async fn bridge_stdio_to_unix(socket_path: &Path) -> Result<()> {
    bridge_stdio_to_unix_as(socket_path, None).await
}

/// [`bridge_stdio_to_unix`] for a worker: names it to the workers' socket first.
pub async fn bridge_stdio_to_unix_as(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
) -> Result<()> {
    bridge_stdio_to_unix_named(socket_path, worker, None).await
}

/// [`bridge_stdio_to_unix_as`], naming the caller too (see [`CALLER_HELLO`]).
pub async fn bridge_stdio_to_unix_named(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
    caller: Option<&str>,
) -> Result<()> {
    bridge_stdio_to_unix_scoped(socket_path, worker, caller, false).await
}

/// [`bridge_stdio_to_unix_named`], for a caller that may only read when `read_only`
/// (see [`READ_ONLY_HELLO`]).
pub async fn bridge_stdio_to_unix_scoped(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
    caller: Option<&str>,
    read_only: bool,
) -> Result<()> {
    let hello = read_only.then(read_only_hello);
    bridge_stdio_to_unix_with(socket_path, worker, caller, hello).await
}

/// [`bridge_stdio_to_unix_named`] for one of Bellona's own agents (see [`ROLE_HELLO`]).
pub async fn bridge_stdio_to_unix_role(
    socket_path: &Path,
    role: &orchestrator_core::agent::Caller,
    caller: Option<&str>,
) -> Result<()> {
    bridge_stdio_to_unix_with(socket_path, None, caller, Some(role_hello(role))).await
}

async fn bridge_stdio_to_unix_with(
    socket_path: &Path,
    worker: Option<&WorkerScope>,
    caller: Option<&str>,
    hello: Option<String>,
) -> Result<()> {
    let stream = UnixStream::connect(socket_path).await?;
    let (sock_read, mut sock_write) = stream.into_split();
    if let Some(hello) = hello {
        sock_write.write_all(hello.as_bytes()).await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }
    if let Some(name) = caller.filter(|n| !n.trim().is_empty()) {
        sock_write.write_all(caller_hello(name).as_bytes()).await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }
    if let Some(worker) = worker {
        sock_write
            .write_all(worker_hello(worker).as_bytes())
            .await?;
        sock_write.write_all(b"\n").await?;
        sock_write.flush().await?;
    }

    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let to_sock = tokio::spawn(async move {
        while let Ok(Some(line)) = stdin.next_line().await {
            if sock_write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if sock_write.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = sock_write.flush().await;
        }
    });

    let mut sock_lines = BufReader::new(sock_read).lines();
    let mut stdout = tokio::io::stdout();
    let from_sock = tokio::spawn(async move {
        while let Ok(Some(line)) = sock_lines.next_line().await {
            if stdout.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdout.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = stdout.flush().await;
        }
    });

    let _ = tokio::try_join!(to_sock, from_sock);
    Ok(())
}
