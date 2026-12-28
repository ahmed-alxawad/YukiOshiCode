#![cfg(unix)]
//! Clients over a real socket: two at once, wrong and missing hello, broken lines, a slow reader,
//! leftover and living sockets, and stopping while calls are open.

use std::{
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::timeout,
};
use yukioshi_agent_protocol::{Handler, PROTOCOL_VERSION, Peer, Reply, RpcError};
use yukioshi_agent_transport::{Endpoint, Limits, Server, TransportError, serve, serve_with};

const WAIT: Duration = Duration::from_secs(5);

struct Probe {
    produced: Arc<AtomicUsize>,
    hanging: mpsc::UnboundedSender<()>,
}

#[async_trait]
impl Handler for Probe {
    async fn call(&self, _peer: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        match method {
            "echo" => Ok(Reply::Value(params)),
            "hang" => {
                let _ = self.hanging.send(());
                std::future::pending::<()>().await;
                Ok(Reply::Value(Value::Null))
            }
            "stream" => {
                let count = params.as_u64().unwrap_or(0);
                let (tx, rx) = mpsc::channel(1);
                let produced = self.produced.clone();
                tokio::spawn(async move {
                    for number in 0..count {
                        if tx.send(json!(number)).await.is_err() {
                            return;
                        }
                        produced.fetch_add(1, Ordering::SeqCst);
                    }
                });
                Ok(Reply::Stream(json!("started"), rx))
            }
            "open" => {
                // A stream that never ends by itself.
                let (tx, rx) = mpsc::channel::<Value>(1);
                tokio::spawn(async move {
                    let _keep_open = tx;
                    std::future::pending::<()>().await;
                });
                Ok(Reply::Stream(json!("open"), rx))
            }
            other => Err(RpcError::new(RpcError::METHOD_NOT_FOUND, format!("no method {other}"))),
        }
    }
}

struct Harness {
    server: Server,
    path: PathBuf,
    produced: Arc<AtomicUsize>,
    hanging: mpsc::UnboundedReceiver<()>,
    _folder: tempfile::TempDir,
}

async fn start(limits: Limits) -> Harness {
    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("agentd.sock");
    let produced = Arc::new(AtomicUsize::new(0));
    let (hanging_tx, hanging) = mpsc::unbounded_channel();
    let handler = Arc::new(Probe { produced: produced.clone(), hanging: hanging_tx });
    let server =
        serve_with(Endpoint::Path(path.clone()), handler, limits).await.expect("server starts");
    Harness { server, path, produced, hanging, _folder: folder }
}

struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    writer: OwnedWriteHalf,
}

impl Client {
    async fn connect(path: &Path) -> Self {
        let stream = UnixStream::connect(path).await.expect("client connects");
        let (reader, writer) = stream.into_split();
        Self { lines: BufReader::new(reader).lines(), writer }
    }

    async fn send(&mut self, value: &Value) {
        let mut line = value.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).await.expect("client writes");
    }

    async fn next(&mut self) -> Value {
        let line = timeout(WAIT, self.lines.next_line())
            .await
            .expect("a line arrives")
            .expect("line reads")
            .expect("the server did not close the connection");
        serde_json::from_str(&line).expect("server sends JSON")
    }

    async fn hello(&mut self) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"protocol_version": PROTOCOL_VERSION}})).await;
        self.next().await
    }

    async fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await;
        self.next().await
    }
}

async fn hello_client(path: &Path) -> Client {
    let mut client = Client::connect(path).await;
    let answer = client.hello().await;
    assert_eq!(answer["result"]["protocol_version"], json!(PROTOCOL_VERSION));
    client
}

/// The answer to `hello` carries the facts that the handler reports, and the protocol version stays.
#[tokio::test]
async fn hello_carries_the_facts_the_backend_reports() {
    struct Facts;

    #[async_trait]
    impl Handler for Facts {
        async fn call(
            &self,
            _peer: &Peer,
            _method: &str,
            _params: Value,
        ) -> Result<Reply, RpcError> {
            Ok(Reply::Value(Value::Null))
        }

        fn hello_extras(&self) -> serde_json::Map<String, Value> {
            json!({"agent_sandbox": "on", "protocol_version": 99}).as_object().unwrap().clone()
        }
    }

    let folder = tempfile::tempdir().expect("temporary folder");
    let path = folder.path().join("facts.sock");
    let server = serve(Endpoint::Path(path.clone()), Arc::new(Facts)).await.expect("server starts");
    let mut client = Client::connect(&path).await;
    let answer = client.hello().await;
    assert_eq!(answer["result"]["agent_sandbox"], json!("on"));
    assert_eq!(answer["result"]["protocol_version"], json!(PROTOCOL_VERSION));
    server.stop().await.expect("server stops");
}

#[tokio::test]
async fn two_clients_get_their_own_answers_at_once() {
    let harness = start(Limits::default()).await;
    let mut first = hello_client(&harness.path).await;
    let mut second = hello_client(&harness.path).await;
    assert_eq!(harness.server.clients(), 2);

    first.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "echo", "params": "a"})).await;
    first.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "echo", "params": "b"})).await;
    second.send(&json!({"jsonrpc": "2.0", "id": 7, "method": "echo", "params": "c"})).await;

    let mut first_answers = [first.next().await, first.next().await];
    first_answers.sort_by_key(|answer| answer["id"].as_u64());
    assert_eq!(first_answers[0]["result"], json!("a"));
    assert_eq!(first_answers[1]["result"], json!("b"));
    assert_eq!(second.next().await["result"], json!("c"));

    drop(first);
    drop(second);
    wait_for_clients(&harness.server, 0).await;
    harness.server.stop().await.expect("stop");
}

async fn wait_for_clients(server: &Server, expected: usize) {
    timeout(WAIT, async {
        while server.clients() != expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("client count settles");
}

#[tokio::test]
async fn wrong_version_names_both_versions_and_keeps_the_line_open() {
    let harness = start(Limits::default()).await;
    let mut client = Client::connect(&harness.path).await;
    client.send(&json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"protocol_version": 99}})).await;
    let refused = client.next().await;
    let message = refused["error"]["message"].as_str().expect("message text");
    assert!(message.contains("99") && message.contains(&PROTOCOL_VERSION.to_string()), "{message}");
    assert_eq!(refused["error"]["data"]["expected"], json!(PROTOCOL_VERSION));
    assert_eq!(harness.server.clients(), 0, "a refused hello is not a client");

    let answer = client.hello().await;
    assert_eq!(answer["result"]["protocol_version"], json!(PROTOCOL_VERSION));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_call_before_hello_is_refused() {
    let harness = start(Limits::default()).await;
    let mut client = Client::connect(&harness.path).await;
    let refused = client.call(1, "echo", json!(1)).await;
    assert_eq!(refused["error"]["code"], json!(RpcError::NOT_ALLOWED));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn broken_json_is_answered_and_the_connection_carries_on() {
    let harness = start(Limits::default()).await;
    let mut client = hello_client(&harness.path).await;
    client.writer.write_all(b"{not json\n").await.expect("writes");
    let parse_error = client.next().await;
    assert_eq!(parse_error["error"]["code"], json!(-32700));
    assert!(parse_error["id"].is_null());

    let answer = client.call(3, "echo", json!("still here")).await;
    assert_eq!(answer["result"], json!("still here"));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn batches_and_bad_envelopes_are_refused_with_null_id() {
    let harness = start(Limits::default()).await;
    let mut client = hello_client(&harness.path).await;
    client.send(&json!([{"jsonrpc": "2.0", "id": 1, "method": "echo"}])).await;
    assert_eq!(client.next().await["error"]["code"], json!(-32600));
    client.send(&json!({"id": 2, "method": "echo"})).await;
    let refused = client.next().await;
    assert_eq!(refused["error"]["code"], json!(-32600));
    assert_eq!(refused["id"], json!(2));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn notifications_get_no_answer() {
    let harness = start(Limits::default()).await;
    let mut client = hello_client(&harness.path).await;
    client.send(&json!({"jsonrpc": "2.0", "method": "echo", "params": "quiet"})).await;
    let answer = client.call(4, "echo", json!("next")).await;
    assert_eq!(answer["id"], json!(4), "the first line back must be the answer to the call");
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_stream_answers_first_then_sends_events_and_an_end() {
    let harness = start(Limits::default()).await;
    let mut client = hello_client(&harness.path).await;
    client.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "stream", "params": 2})).await;
    assert_eq!(client.next().await, json!({"jsonrpc": "2.0", "id": 5, "result": "started"}));
    assert_eq!(client.next().await["params"], json!({"id": 5, "value": 0}));
    assert_eq!(client.next().await["params"], json!({"id": 5, "value": 1}));
    assert_eq!(client.next().await["params"], json!({"id": 5, "end": true}));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_slow_reader_neither_blocks_others_nor_fills_memory() {
    let limits = Limits {
        outbox_bytes: 64 * 1024,
        stop_grace: Duration::from_millis(100),
        ..Limits::default()
    };
    let harness = start(limits).await;
    let mut slow = hello_client(&harness.path).await;
    let mut fast = hello_client(&harness.path).await;
    // The slow client never reads its stream.
    slow.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "stream", "params": 10_000_000})).await;

    let answer = fast.call(2, "echo", json!("fast")).await;
    assert_eq!(answer["result"], json!("fast"));
    let produced = harness.produced.load(Ordering::SeqCst);
    // Socket buffers plus the outbox bound what can be produced; the producer must be held back.
    assert!(produced < 200_000, "producer ran ahead of a stuck client: {produced}");
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_call_over_the_per_client_limit_is_refused() {
    let limits =
        Limits { calls_per_client: 1, stop_grace: Duration::from_millis(100), ..Limits::default() };
    let mut harness = start(limits).await;
    let mut client = hello_client(&harness.path).await;
    client.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "hang"})).await;
    timeout(WAIT, harness.hanging.recv()).await.expect("first call started");
    let refused = client.call(2, "echo", json!(1)).await;
    assert_eq!(refused["error"]["code"], json!(-32011));
    assert_eq!(refused["id"], json!(2));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_line_over_eight_megabytes_is_refused_and_the_connection_closed() {
    let harness = start(Limits::default()).await;
    let client = hello_client(&harness.path).await;
    let big = vec![b'a'; 8 * 1024 * 1024 + 16];
    // The server stops reading early, so the write may fail. The refusal is what is checked.
    let (mut reader, mut writer) = (client.lines, client.writer);
    let sender = tokio::spawn(async move {
        let _ = writer.write_all(&big).await;
        let _ = writer.write_all(b"\n").await;
    });
    let line = timeout(WAIT, reader.next_line())
        .await
        .expect("refusal arrives")
        .expect("reads")
        .expect("a line");
    let refused: Value = serde_json::from_str(&line).expect("JSON");
    assert_eq!(refused["error"]["code"], json!(-32600));
    let after = timeout(WAIT, reader.next_line()).await.expect("closes").expect("reads");
    assert!(after.is_none(), "the connection must close after the refusal");
    sender.abort();
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_client_that_never_says_hello_is_dropped() {
    let limits = Limits { hello_timeout: Duration::from_millis(100), ..Limits::default() };
    let harness = start(limits).await;
    let mut client = Client::connect(&harness.path).await;
    let after =
        timeout(WAIT, client.lines.next_line()).await.expect("connection ends").expect("reads");
    assert!(after.is_none());
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_client_over_the_connection_limit_is_told_why_and_closed() {
    let limits = Limits { connections: 2, ..Limits::default() };
    let harness = start(limits).await;
    let _first = Client::connect(&harness.path).await;
    let _second = Client::connect(&harness.path).await;
    let mut refused = Client::connect(&harness.path).await;

    let answer = refused.next().await;
    assert_eq!(answer["id"], Value::Null);
    assert_eq!(answer["error"]["code"], json!(-32013));
    let after =
        timeout(WAIT, refused.lines.next_line()).await.expect("connection ends").expect("reads");
    assert!(after.is_none());
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn stop_while_calls_are_open_answers_them_and_returns() {
    let limits = Limits { stop_grace: Duration::from_millis(100), ..Limits::default() };
    let mut harness = start(limits).await;
    let mut client = hello_client(&harness.path).await;
    client.send(&json!({"jsonrpc": "2.0", "id": 9, "method": "hang"})).await;
    timeout(WAIT, harness.hanging.recv()).await.expect("call started");

    timeout(WAIT, harness.server.stop()).await.expect("stop returns").expect("stop is clean");
    let answer = client.next().await;
    assert_eq!(answer["id"], json!(9));
    assert_eq!(answer["error"]["code"], json!(-32012));
    assert!(!harness.path.exists(), "the socket file is removed on stop");
}

#[tokio::test]
async fn a_leftover_socket_from_a_dead_backend_is_replaced() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("agentd.sock");
    drop(UnixListener::bind(&path).expect("leftover socket"));
    assert!(path.exists());

    let handler = Arc::new(Probe {
        produced: Arc::new(AtomicUsize::new(0)),
        hanging: mpsc::unbounded_channel().0,
    });
    let server = serve(Endpoint::Path(path.clone()), handler).await.expect("server takes over");
    let mut client = hello_client(&path).await;
    assert_eq!(client.call(1, "echo", json!("new")).await["result"], json!("new"));
    server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_living_backend_keeps_its_socket() {
    let harness = start(Limits::default()).await;
    let handler = Arc::new(Probe {
        produced: Arc::new(AtomicUsize::new(0)),
        hanging: mpsc::unbounded_channel().0,
    });
    let second = serve(Endpoint::Path(harness.path.clone()), handler).await;
    assert!(
        matches!(second, Err(TransportError::AlreadyRunning(_))),
        "second server must be refused"
    );

    let mut client = hello_client(&harness.path).await;
    assert_eq!(client.call(1, "echo", json!("still mine")).await["result"], json!("still mine"));
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn two_servers_racing_for_one_leftover_socket_leave_exactly_one() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("agentd.sock");
    drop(UnixListener::bind(&path).expect("leftover socket"));
    let make = || {
        Arc::new(Probe {
            produced: Arc::new(AtomicUsize::new(0)),
            hanging: mpsc::unbounded_channel().0,
        })
    };
    let (a, b) = tokio::join!(
        serve(Endpoint::Path(path.clone()), make()),
        serve(Endpoint::Path(path.clone()), make()),
    );
    let winners = [a.is_ok(), b.is_ok()].iter().filter(|won| **won).count();
    assert_eq!(winners, 1);
}

#[tokio::test]
async fn a_regular_file_at_the_socket_path_is_not_deleted() {
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("agentd.sock");
    std::fs::write(&path, b"keep me").expect("writes file");
    let handler = Arc::new(Probe {
        produced: Arc::new(AtomicUsize::new(0)),
        hanging: mpsc::unbounded_channel().0,
    });
    let refused = serve(Endpoint::Path(path.clone()), handler).await;
    assert!(matches!(refused, Err(TransportError::NotASocket(_))));
    assert_eq!(std::fs::read(&path).expect("file still there"), b"keep me");
}

#[tokio::test]
async fn an_own_folder_is_tightened_to_0700() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("folder");
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = folder.path().join("agentd.sock");
    let handler = Arc::new(Probe {
        produced: Arc::new(AtomicUsize::new(0)),
        hanging: mpsc::unbounded_channel().0,
    });
    let server =
        serve(Endpoint::Path(path.clone()), handler).await.expect("own folder is tightened");
    let mode = std::fs::metadata(folder.path()).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    server.stop().await.expect("stop");
}

#[tokio::test]
async fn a_client_that_leaves_during_an_open_stream_is_gone() {
    let harness = start(Limits::default()).await;
    let mut client = hello_client(&harness.path).await;
    let answer = client.call(1, "open", json!(null)).await;
    assert_eq!(answer["result"], json!("open"));
    assert_eq!(harness.server.clients(), 1);

    drop(client);
    wait_for_clients(&harness.server, 0).await;
    harness.server.stop().await.expect("stop");
}

#[tokio::test]
async fn stop_does_not_wait_for_an_open_stream() {
    let limits = Limits { stop_grace: Duration::from_secs(30), ..Limits::default() };
    let harness = start(limits).await;
    let mut client = hello_client(&harness.path).await;
    let answer = client.call(1, "open", json!(null)).await;
    assert_eq!(answer["result"], json!("open"));

    timeout(WAIT, harness.server.stop())
        .await
        .expect("stop returns before the grace")
        .expect("clean");
    drop(client);
}

#[tokio::test]
async fn served_counts_a_client_that_left_before_anyone_looked() {
    let harness = start(Limits::default()).await;
    let client = hello_client(&harness.path).await;
    drop(client);
    wait_for_clients(&harness.server, 0).await;
    assert_eq!(harness.server.served(), 1);
    harness.server.stop().await.expect("stop");
}

/// A client of this user checks the socket before it sends anything.
#[cfg(unix)]
#[tokio::test]
async fn only_a_socket_of_this_user_in_a_folder_of_its_own_is_connected_to() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().expect("temporary folder");
    let socket = folder.path().join("s.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("binds");
    let connect = yukioshi_agent_transport::connect_own_socket;
    connect(&socket).await.expect("an own socket is used");
    let link = folder.path().join("link.sock");
    std::os::unix::fs::symlink(&socket, &link).expect("link");
    let file = folder.path().join("file.sock");
    std::fs::write(&file, "").expect("file");
    for bad in [&link, &file] {
        let error = connect(bad).await.expect_err("refused");
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{error}");
    }
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let error = connect(&socket).await.expect_err("a folder others can write is refused");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{error}");
}
