//! The task that owns one agent session. The job table never waits for an agent: it puts commands
//! in a short queue and hears back through its own inbox.

use std::{sync::Arc, time::Duration};

use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};
use yukioshi_agent_protocol::{
    Adapter, AdapterEvent, AgentError, Answer, SendMode, Session, SessionSpec,
};

const OPEN_TIMEOUT: Duration = Duration::from_secs(120);
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const CLOSE_GRACE: Duration = Duration::from_secs(10);
const QUEUED_COMMANDS: usize = 32;
const QUEUED_EVENTS: usize = 64;

pub enum Command {
    Send(String, SendMode),
    Answer(String, Answer),
    Interrupt,
}

/// What a session reports to the job table.
pub enum Report {
    Event(AdapterEvent),
    Opened {
        native_session_id: Option<String>,
    },
    /// The first text of the session reached the agent.
    Delivered,
    Failed(AgentError),
    /// The event channel is closed: the agent has nothing more to say.
    Gone,
}

pub struct SessionTask {
    commands: mpsc::Sender<Command>,
    task: JoinHandle<()>,
}

/// Where and how to open a session.
pub struct Opening {
    pub adapter: Arc<dyn Adapter>,
    pub spec: SessionSpec,
    pub first_text: String,
}

impl SessionTask {
    /// Opens a session and sends the first text. `report` is called for everything that happens;
    /// it gives up when the job table is gone.
    pub fn start<F>(opening: Opening, previous: Option<JoinHandle<()>>, report: F) -> Self
    where
        F: Fn(Report) -> ReportFuture + Send + Sync + Clone + 'static,
    {
        let (commands, queue) = mpsc::channel(QUEUED_COMMANDS);
        let task = tokio::spawn(async move {
            // Two processes must not work on the same agent session at once.
            if let Some(previous) = previous {
                let _ = timeout(CLOSE_GRACE * 2, previous).await;
            }
            run(opening, queue, report).await;
        });
        Self { commands, task }
    }

    /// False when the agent does not take commands any more.
    pub fn command(&self, command: Command) -> bool {
        self.commands.try_send(command).is_ok()
    }

    /// Ends the session. The handle finishes when it is closed.
    pub fn close(self) -> JoinHandle<()> {
        self.task
    }
}

pub type ReportFuture = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

async fn run<F>(opening: Opening, mut queue: mpsc::Receiver<Command>, report: F)
where
    F: Fn(Report) -> ReportFuture + Send + Sync + Clone + 'static,
{
    let (events, mut incoming) = mpsc::channel(QUEUED_EVENTS);
    let forward = report.clone();
    // Runs beside the calls below: an adapter waits when its events are not taken.
    tokio::spawn(async move {
        while let Some(event) = incoming.recv().await {
            forward(Report::Event(event)).await;
        }
        forward(Report::Gone).await;
    });

    let opened = timeout(OPEN_TIMEOUT, opening.adapter.open(opening.spec, events)).await;
    let session = match opened.unwrap_or(Err(AgentError::Timeout(OPEN_TIMEOUT))) {
        Ok(session) => session,
        Err(error) => return report(Report::Failed(error)).await,
    };
    let native_session_id = session.native_session_id();
    report(Report::Opened { native_session_id }).await;

    // The job may have been stopped while the session opened: then the task is not sent at all.
    if !queue.is_closed() {
        match call(session.send(&opening.first_text, SendMode::Queue)).await {
            Ok(()) => report(Report::Delivered).await,
            Err(error) => report(Report::Failed(error)).await,
        }
    }
    // Ends when the job table drops the sender.
    while let Some(command) = queue.recv().await {
        match execute(&*session, command).await {
            Ok(()) => {}
            // Not a reason to give the job up.
            Err(error @ AgentError::Unsupported(_)) => tracing::warn!(%error, "ignored"),
            Err(error) => report(Report::Failed(error)).await,
        }
    }
    let deadline = Instant::now() + CLOSE_GRACE * 2;
    match timeout_at(deadline, session.close(CLOSE_GRACE)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "closing a session failed"),
        Err(_) => tracing::warn!("closing a session took too long"),
    }
}

async fn call(future: impl Future<Output = Result<(), AgentError>>) -> Result<(), AgentError> {
    timeout(CALL_TIMEOUT, future).await.unwrap_or(Err(AgentError::Timeout(CALL_TIMEOUT)))
}

async fn execute(session: &dyn Session, command: Command) -> Result<(), AgentError> {
    match command {
        Command::Send(text, mode) => call(session.send(&text, mode)).await,
        Command::Answer(id, answer) => call(session.answer(&id, answer)).await,
        Command::Interrupt => call(session.interrupt()).await,
    }
}
