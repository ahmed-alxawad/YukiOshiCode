//! One client connection. Reads requests, runs their calls at once, and writes the answers and the
//! stream events. Every connection has its own limits, so a slow client only waits for itself.

use std::{
    collections::HashMap,
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    task::{Id, JoinError, JoinHandle, JoinSet},
    time::{sleep, timeout},
};
use yukioshi_agent_protocol::{Handler, Membership, Peer, Reply, RpcError};

use crate::{
    Limits,
    rpc::{self, Incoming},
    wire::{self, ReadLine},
};

/// Messages that may wait for the writer. The byte budget is the limit that matters.
const QUEUED_MESSAGES: usize = 1024;
/// Requests read ahead of the calls that run them.
const READ_AHEAD: usize = 16;
/// Time given to the writer to send the answers of a stop. A client that does not read gets no more.
const FLUSH_GRACE: Duration = Duration::from_millis(500);

/// Shared by all connections of one server.
pub(crate) struct Context {
    pub handler: Arc<dyn Handler>,
    pub limits: Limits,
    pub clients: Arc<AtomicUsize>,
    /// Clients that said hello since the start, including those that have left.
    pub served: Arc<AtomicUsize>,
    /// The supervisor's check of its children. Without it, callers are judged by marks only.
    pub members: Option<Arc<dyn Membership>>,
}

/// Why a connection ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The client closed its side and every call has been answered.
    Finished,
    /// The client went away or stopped reading.
    Gone,
    /// The server is stopping.
    Stopped,
    /// The client sent a line that is too long, or it did not say hello in time.
    Refused,
}

/// A message on its way to the writer. It keeps its bytes in the byte budget until written.
struct Queued {
    bytes: Vec<u8>,
    _space: OwnedSemaphorePermit,
}

/// The sending side of a connection. Waits while the client is slow and the budget is used up, but
/// not once the server stops.
#[derive(Clone)]
struct Outbox {
    queue: mpsc::Sender<Queued>,
    space: Arc<Semaphore>,
    capacity: u32,
    stop: watch::Receiver<bool>,
}

/// The writer has ended, so the client is gone.
struct Gone;

impl Outbox {
    async fn send(&self, message: &Value) -> Result<(), Gone> {
        let bytes = wire::encode(message);
        if bytes.len() > self.capacity as usize {
            let text = "the answer is larger than the connection allows";
            let too_large = rpc::error(&id_of(message), RpcError::new(RpcError::INTERNAL, text));
            return self.send_bytes(wire::encode(&too_large)).await;
        }
        self.send_bytes(bytes).await
    }

    /// An event that is too large is replaced by an error value in the same stream. A null id would
    /// not tell the client which stream lost the item.
    async fn send_event(&self, id: &Value, mut event: Value) -> Result<(), Gone> {
        // An item that names a notification of its own is sent as that, not as a stream item.
        if let Some(Value::String(method)) =
            event.as_object_mut().and_then(|o| o.remove(rpc::NOTIFY))
        {
            return self.send(&rpc::notification(&method, event)).await;
        }
        let bytes = wire::encode(&rpc::event(id, event));
        if bytes.len() <= self.capacity as usize {
            return self.send_bytes(bytes).await;
        }
        let text = "the event is larger than the connection allows";
        let error = json!({"error": {"code": RpcError::INTERNAL, "message": text}});
        self.send(&rpc::event(id, error)).await
    }

    async fn send_bytes(&self, bytes: Vec<u8>) -> Result<(), Gone> {
        // A message bigger than the whole budget could never get its space, so waiting for it
        // would hang the connection for ever. The connection ends instead.
        if bytes.len() > self.capacity as usize {
            return Err(Gone);
        }
        let needed = bytes.len() as u32;
        let space = match self.space.clone().try_acquire_many_owned(needed) {
            Ok(space) => space,
            Err(_) => {
                let wait = self.space.clone().acquire_many_owned(needed);
                self.unless_stopped(wait).await?.map_err(|_| Gone)?
            }
        };
        self.unless_stopped(self.queue.send(Queued { bytes, _space: space }))
            .await?
            .map_err(|_| Gone)
    }

    /// Waits for `pending`, unless the server stops first. A stopping server does not wait for a
    /// client that has stopped reading.
    async fn unless_stopped<T>(&self, pending: impl Future<Output = T>) -> Result<T, Gone> {
        let mut stop = self.stop.clone();
        tokio::select! {
            biased;
            value = pending => Ok(value),
            () = stopped(&mut stop) => Err(Gone),
        }
    }
}

/// The line that tells a client the server has no room for it. Sent before the connection is closed.
pub(crate) fn too_many_clients_line(limit: usize) -> Vec<u8> {
    let text = format!("this backend already serves {limit} clients; close one and try again");
    wire::encode(&rpc::error(&Value::Null, RpcError::new(rpc::TOO_MANY_CLIENTS, text)))
}

fn id_of(message: &Value) -> Value {
    message.get("id").cloned().unwrap_or(Value::Null)
}

/// Counts this connection among the clients for as long as it lives.
struct ClientCount(Arc<AtomicUsize>);

impl ClientCount {
    fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for ClientCount {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) async fn run<R, W>(
    input: R,
    output: W,
    peer: Peer,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let limits = ctx.limits.clone();
    let (queue_tx, queue_rx) = mpsc::channel(QUEUED_MESSAGES);
    let outbox = Outbox {
        queue: queue_tx,
        space: Arc::new(Semaphore::new(limits.outbox_bytes as usize)),
        capacity: limits.outbox_bytes,
        stop: stop.clone(),
    };
    let mut writer = tokio::spawn(write_queue(output, queue_rx, limits.write_stall));
    let (request_tx, mut requests) = mpsc::channel(READ_AHEAD);
    let reader = tokio::spawn(read_requests(input, request_tx));
    let (streams_end, _) = watch::channel(false);
    let mut session = Session {
        ctx,
        peer,
        outbox,
        slots: Arc::new(Semaphore::new(limits.calls_per_client)),
        calls: JoinSet::new(),
        waiting: HashMap::new(),
        greeted: false,
        counted: None,
        streams_end,
    };
    let end = session.serve(&mut requests, &mut stop, &mut writer).await;
    reader.abort();
    session.close(end, writer, limits.stop_grace).await;
}

async fn write_queue<W: AsyncWrite + Unpin>(
    mut output: W,
    mut queue: mpsc::Receiver<Queued>,
    stall: Duration,
) -> io::Result<()> {
    while let Some(message) = queue.recv().await {
        let written = timeout(stall, async {
            output.write_all(&message.bytes).await?;
            output.flush().await
        })
        .await;
        match written {
            Ok(result) => result?,
            Err(_) => {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the client stopped reading"));
            }
        }
    }
    Ok(())
}

async fn read_requests<R: AsyncRead + Unpin>(input: R, requests: mpsc::Sender<Incoming>) {
    let mut input = BufReader::new(input);
    loop {
        let incoming = match wire::read_line(&mut input).await {
            Ok(ReadLine::Line(line)) => rpc::parse(&line),
            Ok(ReadLine::TooLong) => {
                let text = format!("a line may be at most {} bytes", wire::MAX_LINE);
                let refused = rpc::error(&Value::Null, RpcError::new(rpc::INVALID_REQUEST, text));
                // If the session is gone, nobody is left to read the refusal.
                let _ = requests.send(Incoming::Fatal(refused)).await;
                return;
            }
            // The end of the stream, or a read that failed: the client is gone.
            Ok(ReadLine::Eof) | Err(_) => return,
        };
        if requests.send(incoming).await.is_err() {
            return;
        }
    }
}

struct Session {
    ctx: Arc<Context>,
    peer: Peer,
    outbox: Outbox,
    /// Calls this connection may still start.
    slots: Arc<Semaphore>,
    calls: JoinSet<()>,
    /// Calls that were asked for an answer and have not given one yet.
    waiting: HashMap<Id, Value>,
    greeted: bool,
    counted: Option<ClientCount>,
    /// Set when no more requests can come, so that open streams end. Calls keep running.
    streams_end: watch::Sender<bool>,
}

impl Session {
    async fn serve(
        &mut self,
        requests: &mut mpsc::Receiver<Incoming>,
        stop: &mut watch::Receiver<bool>,
        writer: &mut JoinHandle<io::Result<()>>,
    ) -> End {
        let hello_deadline = sleep(self.ctx.limits.hello_timeout);
        tokio::pin!(hello_deadline);
        let mut input_open = true;
        loop {
            if !input_open && self.calls.is_empty() {
                return End::Finished;
            }
            tokio::select! {
                biased;
                _ = stopped(stop) => return End::Stopped,
                _ = &mut *writer => return End::Gone,
                _ = &mut hello_deadline, if !self.greeted => return End::Refused,
                Some(joined) = self.calls.join_next_with_id(), if !self.calls.is_empty() => {
                    self.call_ended(joined).await;
                }
                incoming = requests.recv(), if input_open => match incoming {
                    Some(incoming) => {
                        if let Err(end) = self.handle(incoming).await {
                            return end;
                        }
                    }
                    None => {
                        input_open = false;
                        self.end_streams();
                    }
                },
            }
        }
    }

    async fn handle(&mut self, incoming: Incoming) -> Result<(), End> {
        match incoming {
            Incoming::Answer(message) => self.outbox.send(&message).await.map_err(|_| End::Gone),
            Incoming::Fatal(message) => {
                // Queued before the writer is closed, so the client still reads it. If the client
                // is gone already, closing the connection is the same outcome.
                let _ = self.outbox.send(&message).await;
                Err(End::Refused)
            }
            Incoming::Call { id, method, params } if method == "hello" => {
                self.greet(id, &params).await
            }
            Incoming::Call { id, .. } if !self.greeted => {
                let text = "send hello first, with the protocol version";
                self.answer(id, Err(RpcError::new(RpcError::NOT_ALLOWED, text))).await
            }
            Incoming::Call { id, method, params } => self.start_call(id, method, params).await,
        }
    }

    async fn greet(&mut self, id: Option<Value>, params: &Value) -> Result<(), End> {
        let outcome = rpc::check_hello(params).and_then(|answer| {
            self.ctx.handler.greeted(params)?;
            Ok(rpc::with_extras(answer, self.ctx.handler.hello_extras()))
        });
        if outcome.is_ok() {
            self.greeted = true;
            if self.counted.is_none() {
                self.ctx.served.fetch_add(1, Ordering::SeqCst);
                self.counted = Some(ClientCount::new(self.ctx.clients.clone()));
            }
        }
        self.answer(id, outcome).await
    }

    /// Answers a call that asked for one. A notification gets no answer, and its error is dropped.
    async fn answer(&self, id: Option<Value>, outcome: Result<Value, RpcError>) -> Result<(), End> {
        let Some(id) = id else {
            return Ok(());
        };
        let message = match outcome {
            Ok(value) => rpc::result(&id, value),
            Err(error) => rpc::error(&id, error),
        };
        self.outbox.send(&message).await.map_err(|_| End::Gone)
    }

    async fn start_call(
        &mut self,
        id: Option<Value>,
        method: String,
        params: Value,
    ) -> Result<(), End> {
        // Refuse at once rather than wait: a client that is waiting on one call must still be able
        // to send the call that releases it.
        let Ok(permit) = self.slots.clone().try_acquire_owned() else {
            let text = format!(
                "this connection already has {} calls open; wait for one to finish",
                self.ctx.limits.calls_per_client
            );
            return self.answer(id, Err(RpcError::new(rpc::TOO_MANY_CALLS, text))).await;
        };
        let handler = self.ctx.handler.clone();
        let peer = self.peer.clone();
        let outbox = self.outbox.clone();
        let asked = id.clone();
        let streams_end = self.streams_end.subscribe();
        let task = self.calls.spawn(async move {
            let _permit = permit;
            run_call(handler, peer, asked, method, params, outbox, streams_end).await;
        });
        if let Some(id) = id {
            self.waiting.insert(task.id(), id);
        }
        Ok(())
    }

    async fn call_ended(&mut self, joined: Result<(Id, ()), JoinError>) {
        match joined {
            Ok((id, ())) => {
                self.waiting.remove(&id);
            }
            Err(error) if error.is_panic() => {
                let Some(id) = self.waiting.remove(&error.id()) else {
                    return;
                };
                let text = "the call failed inside the backend";
                // A closed outbox means the client is gone, so there is no one to tell.
                let _ = self.answer(Some(id), Err(RpcError::new(RpcError::INTERNAL, text))).await;
            }
            // Cancelled by close: it stays in `waiting` so that it gets a stopping answer.
            Err(_) => {}
        }
    }

    /// Waits for every call to end. A closed outbox does not stop the wait: the calls must still
    /// end, and their answers are simply dropped.
    async fn drain(&mut self) {
        while let Some(joined) = self.calls.join_next_with_id().await {
            self.call_ended(joined).await;
        }
    }

    async fn abort_calls(&mut self) {
        self.calls.abort_all();
        self.drain().await;
    }

    fn end_streams(&self) {
        self.streams_end.send_replace(true);
    }

    async fn close(mut self, end: End, mut writer: JoinHandle<io::Result<()>>, grace: Duration) {
        match end {
            End::Finished => {}
            End::Gone | End::Refused => self.abort_calls().await,
            End::Stopped => {
                // A stream never ends by itself, so waiting for one would only use the grace.
                self.end_streams();
                if timeout(grace, self.drain()).await.is_err() {
                    self.abort_calls().await;
                }
                // Once the server stops, sends do not wait for room, so this does not wait either.
                self.answer_stopping().await;
            }
        }
        // Dropping the last sender lets the writer send what is queued, then end.
        drop(self.outbox);
        // A writer that already ended was polled by `serve`, and must not be polled again.
        if !writer.is_finished() && timeout(FLUSH_GRACE, &mut writer).await.is_err() {
            writer.abort();
        }
    }

    /// Tells every call that did not finish that the backend is stopping.
    async fn answer_stopping(&mut self) {
        let unfinished: Vec<Value> = self.waiting.drain().map(|(_, id)| id).collect();
        for id in unfinished {
            let text = "the backend is stopping; the call did not finish";
            let _ = self.answer(Some(id), Err(RpcError::new(rpc::STOPPING, text))).await;
        }
    }
}

/// Resolves when the server stops. A server that was dropped counts as stopped.
pub(crate) async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopping| *stopping).await;
}

/// Resolves when the open streams must end. The watch guard is not kept across an await, so the
/// connection task stays `Send`.
async fn ended(streams_end: &mut watch::Receiver<bool>) {
    let _ = streams_end.wait_for(|end| *end).await;
}

/// A connection task that panicked is a bug: pass the panic on instead of hiding it.
pub(crate) fn resume_panics(joined: Result<(), JoinError>) {
    if let Err(error) = joined
        && let Ok(panic) = error.try_into_panic()
    {
        std::panic::resume_unwind(panic);
    }
}

async fn run_call(
    handler: Arc<dyn Handler>,
    peer: Peer,
    id: Option<Value>,
    method: String,
    params: Value,
    outbox: Outbox,
    streams_end: watch::Receiver<bool>,
) {
    let reply = handler.call(&peer, &method, params).await;
    let Some(id) = id else {
        return;
    };
    let sent = match reply {
        Ok(Reply::Value(value)) => outbox.send(&rpc::result(&id, value)).await,
        Ok(Reply::Stream(first, events)) => stream(&outbox, &id, first, events, streams_end).await,
        Err(error) => outbox.send(&rpc::error(&id, error)).await,
    };
    // A client that is gone has nobody left to answer.
    let _ = sent;
}

/// Answers with the first value, then sends the rest as events until the handler ends the stream
/// or the client can send nothing more.
async fn stream(
    outbox: &Outbox,
    id: &Value,
    first: Value,
    mut events: mpsc::Receiver<Value>,
    mut streams_end: watch::Receiver<bool>,
) -> Result<(), Gone> {
    outbox.send(&rpc::result(id, first)).await?;
    loop {
        tokio::select! {
            biased;
            () = ended(&mut streams_end) => break,
            event = events.recv() => match event {
                Some(event) => outbox.send_event(id, event).await?,
                None => break,
            },
        }
    }
    outbox.send(&rpc::stream_end(id)).await
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use serde_json::json;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines},
        sync::watch,
        task::JoinHandle,
    };
    use yukioshi_agent_protocol::PROTOCOL_VERSION;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    /// "open" starts a stream that never ends by itself. "gate" answers once the test opens it.
    struct Gated {
        gate: watch::Receiver<bool>,
    }

    #[async_trait]
    impl Handler for Gated {
        async fn call(
            &self,
            _peer: &Peer,
            method: &str,
            _params: Value,
        ) -> Result<Reply, RpcError> {
            match method {
                "open" => {
                    let (tx, rx) = mpsc::channel::<Value>(1);
                    tokio::spawn(async move {
                        let _keep_open = tx;
                        std::future::pending::<()>().await;
                    });
                    Ok(Reply::Stream(json!("open"), rx))
                }
                "gate" => {
                    let mut gate = self.gate.clone();
                    let _ = gate.wait_for(|open| *open).await;
                    Ok(Reply::Value(json!("through")))
                }
                "big" => {
                    let (tx, rx) = mpsc::channel::<Value>(1);
                    let _ = tx.send(json!("x".repeat(2000))).await;
                    Ok(Reply::Stream(json!("big"), rx))
                }
                other => {
                    Err(RpcError::new(RpcError::METHOD_NOT_FOUND, format!("no method {other}")))
                }
            }
        }
    }

    async fn send(input: &mut DuplexStream, value: Value) {
        let line = format!("{value}\n");
        input.write_all(line.as_bytes()).await.expect("input is open");
    }

    async fn next(output: &mut Lines<BufReader<DuplexStream>>) -> Value {
        let line = timeout(WAIT, output.next_line())
            .await
            .expect("a line arrives")
            .expect("line reads")
            .expect("the output is open");
        serde_json::from_str(&line).expect("JSON")
    }

    /// Like stdin: the client closes its side, and calls that were running still get answers.
    #[tokio::test]
    async fn closed_input_ends_open_streams_and_lets_running_calls_finish() {
        let (open_gate, gate) = watch::channel(false);
        let (_stop, stop) = watch::channel(false);
        let (mut input, server_input) = tokio::io::duplex(1 << 16);
        let (server_output, output) = tokio::io::duplex(1 << 16);
        let ctx = Arc::new(Context {
            handler: Arc::new(Gated { gate }),
            limits: Limits::default(),
            clients: Arc::new(AtomicUsize::new(0)),
            served: Arc::new(AtomicUsize::new(0)),
            members: None,
        });
        let peer = Peer { pid: None, is_agent_child: false };
        let connection = tokio::spawn(run(server_input, server_output, peer, ctx, stop));
        let mut output = BufReader::new(output).lines();

        send(&mut input, json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"protocol_version": PROTOCOL_VERSION}})).await;
        send(&mut input, json!({"jsonrpc": "2.0", "id": 1, "method": "open"})).await;
        send(&mut input, json!({"jsonrpc": "2.0", "id": 2, "method": "gate"})).await;
        assert_eq!(next(&mut output).await["id"], json!(0));
        assert_eq!(next(&mut output).await["result"], json!("open"));

        drop(input);
        open_gate.send_replace(true);

        let mut answered = false;
        let mut ended = false;
        while !(answered && ended) {
            let line = next(&mut output).await;
            answered |= line["id"] == json!(2) && line["result"] == json!("through");
            ended |= line["params"]["id"] == json!(1) && line["params"]["end"] == json!(true);
        }
        timeout(WAIT, connection).await.expect("the connection ends").expect("no panic");
    }

    /// Produces events without end. The count shows how many were taken from the stream.
    struct Flood {
        sent: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Handler for Flood {
        async fn call(
            &self,
            _peer: &Peer,
            method: &str,
            _params: Value,
        ) -> Result<Reply, RpcError> {
            if method != "flood" {
                return Err(RpcError::new(
                    RpcError::METHOD_NOT_FOUND,
                    format!("no method {method}"),
                ));
            }
            let (tx, rx) = mpsc::channel::<Value>(1);
            let sent = self.sent.clone();
            tokio::spawn(async move {
                while tx.send(json!("x".repeat(1000))).await.is_ok() {
                    sent.fetch_add(1, Ordering::SeqCst);
                }
            });
            Ok(Reply::Stream(json!("flood"), rx))
        }
    }

    /// Starts a connection whose client never reads, so its outbox fills up. Returns the pieces the
    /// test needs to drive it.
    async fn stalled_connection(
        limits: Limits,
    ) -> (DuplexStream, DuplexStream, watch::Sender<bool>, Arc<AtomicUsize>, JoinHandle<()>) {
        let sent = Arc::new(AtomicUsize::new(0));
        let (stop_tx, stop) = watch::channel(false);
        let (mut input, server_input) = tokio::io::duplex(1 << 16);
        let (server_output, output) = tokio::io::duplex(2048);
        let ctx = Arc::new(Context {
            handler: Arc::new(Flood { sent: sent.clone() }),
            limits,
            clients: Arc::new(AtomicUsize::new(0)),
            served: Arc::new(AtomicUsize::new(0)),
            members: None,
        });
        let peer = Peer { pid: None, is_agent_child: false };
        let connection = tokio::spawn(run(server_input, server_output, peer, ctx, stop));
        send(&mut input, json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"protocol_version": PROTOCOL_VERSION}})).await;
        send(&mut input, json!({"jsonrpc": "2.0", "id": 1, "method": "flood"})).await;
        (input, output, stop_tx, sent, connection)
    }

    /// Waits until the stream stops producing: it is then blocked by the full outbox. Yields only,
    /// no timer, so the wait ends as soon as the stream is stuck.
    async fn until_stalled(sent: &AtomicUsize) {
        let mut last = usize::MAX;
        loop {
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
            let now = sent.load(Ordering::SeqCst);
            if now == last {
                return;
            }
            last = now;
        }
    }

    /// A client that does not read must not hold up a stop: the stop ends in about two seconds.
    #[tokio::test]
    async fn a_full_outbox_does_not_delay_stop() {
        let limits = Limits { outbox_bytes: 4096, ..Limits::default() };
        let (_input, _output, stop, sent, connection) = stalled_connection(limits).await;
        timeout(WAIT, until_stalled(&sent)).await.expect("the outbox fills up");

        stop.send_replace(true);
        timeout(Duration::from_secs(3), connection)
            .await
            .expect("the stop ends within about two seconds")
            .expect("no panic");
    }

    /// A refused call waits for the full outbox too. It must not keep the connection from stopping.
    #[tokio::test]
    async fn a_refusal_waiting_for_a_full_outbox_does_not_delay_stop() {
        let limits = Limits { outbox_bytes: 4096, calls_per_client: 1, ..Limits::default() };
        let (mut input, _output, stop, sent, connection) = stalled_connection(limits).await;
        timeout(WAIT, until_stalled(&sent)).await.expect("the outbox fills up");
        for id in 2..42 {
            send(&mut input, json!({"jsonrpc": "2.0", "id": id, "method": "flood"})).await;
        }

        stop.send_replace(true);
        timeout(Duration::from_secs(3), connection)
            .await
            .expect("the stop ends within about two seconds")
            .expect("no panic");
    }

    /// An event bigger than the outbox must not vanish: the client sees the stream say what went
    /// wrong, with the stream's own id, and the stream still ends.
    #[tokio::test]
    async fn a_message_that_can_never_fit_the_outbox_ends_the_send() {
        let (queue, _receiver) = mpsc::channel(8);
        let (_stop, stop) = watch::channel(false);
        let outbox = Outbox { queue, space: Arc::new(Semaphore::new(16)), capacity: 16, stop };
        let message = json!({"jsonrpc": "2.0", "id": 1, "result": "x".repeat(100)});
        let sent = timeout(WAIT, outbox.send(&message)).await;
        assert!(matches!(sent, Ok(Err(Gone))), "the send must end, not wait for space");
    }

    #[tokio::test]
    async fn an_event_larger_than_the_outbox_is_replaced_inside_its_stream() {
        let (_open_gate, gate) = watch::channel(false);
        let (_stop, stop) = watch::channel(false);
        let (mut input, server_input) = tokio::io::duplex(1 << 16);
        let (server_output, output) = tokio::io::duplex(1 << 16);
        let limits = Limits { outbox_bytes: 1024, ..Limits::default() };
        let ctx = Arc::new(Context {
            handler: Arc::new(Gated { gate }),
            limits,
            clients: Arc::new(AtomicUsize::new(0)),
            served: Arc::new(AtomicUsize::new(0)),
            members: None,
        });
        let peer = Peer { pid: None, is_agent_child: false };
        let connection = tokio::spawn(run(server_input, server_output, peer, ctx, stop));
        let mut output = BufReader::new(output).lines();

        send(&mut input, json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"protocol_version": PROTOCOL_VERSION}})).await;
        send(&mut input, json!({"jsonrpc": "2.0", "id": 1, "method": "big"})).await;
        assert_eq!(next(&mut output).await["id"], json!(0));
        assert_eq!(next(&mut output).await["result"], json!("big"));

        let event = next(&mut output).await;
        assert_eq!(event["method"], json!("event"));
        assert_eq!(event["params"]["id"], json!(1));
        assert_eq!(event["params"]["value"]["error"]["code"], json!(RpcError::INTERNAL));
        let end = next(&mut output).await;
        assert_eq!(end["params"], json!({"id": 1, "end": true}));

        drop(input);
        timeout(WAIT, connection).await.expect("the connection ends").expect("no panic");
    }
}
