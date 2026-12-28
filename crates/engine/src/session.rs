//! The task that owns one agent session. The job table never waits for an agent: it puts commands
//! in a short queue and hears back through its own inbox.

use std::{sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};
use yukioshi_agent_protocol::{
    Adapter, AdapterEvent, AgentError, Answer, Scope, SendMode, Session, SessionSpec,
};

const OPEN_TIMEOUT: Duration = Duration::from_secs(120);
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Short, because an agent that hangs is interrupted before it is replaced.
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(5);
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
        /// Answered once the id is on disk. The text is sent only then.
        stored: oneshot::Sender<()>,
    },
    /// The oldest text that was on its way reached the agent.
    Delivered,
    Failed(AgentError),
    /// The agent would not open the session at all, before any turn.
    Refused(AgentError),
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
    pub fn start<F>(opening: Opening, report: F) -> Self
    where
        F: Fn(Report) -> ReportFuture + Send + Sync + Clone + 'static,
    {
        let (commands, queue) = mpsc::channel(QUEUED_COMMANDS);
        let task = tokio::spawn(run(opening, queue, report));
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
        Err(error) => return report(Report::Refused(error)).await,
    };
    let native_session_id = session.native_session_id();
    let (stored, id_is_stored) = oneshot::channel();
    report(Report::Opened { native_session_id, stored }).await;

    // Not answered when the job was stopped while the session opened: then nothing is sent.
    if id_is_stored.await.is_ok() && !queue.is_closed() {
        match call(session.send(&opening.first_text, SendMode::Queue), CALL_TIMEOUT).await {
            Ok(()) => report(Report::Delivered).await,
            Err(error) => report(Report::Failed(error)).await,
        }
    }
    // Ends when the job table drops the sender.
    while let Some(command) = queue.recv().await {
        // A session that is being let go is only asked to stop, not given more to do.
        if queue.is_closed() && !matches!(command, Command::Interrupt) {
            continue;
        }
        match command {
            Command::Send(text, mode) => {
                match call(session.send(&text, mode), CALL_TIMEOUT).await {
                    Ok(()) => report(Report::Delivered).await,
                    Err(error) => report(Report::Failed(error)).await,
                }
            }
            Command::Answer(id, answer) => {
                if let Err(error) = respond(&*session, &id, answer).await {
                    report(Report::Failed(error)).await;
                }
            }
            Command::Interrupt => match call(session.interrupt(), INTERRUPT_TIMEOUT).await {
                Ok(()) => {}
                // Not a reason to give the job up.
                Err(error @ AgentError::Unsupported(_)) => tracing::warn!(%error, "ignored"),
                Err(error) => report(Report::Failed(error)).await,
            },
        }
    }
    let deadline = Instant::now() + CLOSE_GRACE * 2;
    match timeout_at(deadline, session.close(CLOSE_GRACE)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "closing a session failed"),
        Err(_) => tracing::warn!("closing a session took too long"),
    }
}

/// An agent that cannot approve for a whole session is answered once; the job table remembers.
async fn respond(session: &dyn Session, id: &str, answer: Answer) -> Result<(), AgentError> {
    let first = call(session.answer(id, answer.clone()), CALL_TIMEOUT).await;
    if matches!(first, Err(AgentError::Unsupported(_))) && answer.scope == Scope::Session {
        let once = Answer { scope: Scope::Once, ..answer };
        return call(session.answer(id, once), CALL_TIMEOUT).await;
    }
    first
}

async fn call(
    future: impl Future<Output = Result<(), AgentError>>,
    limit: Duration,
) -> Result<(), AgentError> {
    timeout(limit, future).await.unwrap_or(Err(AgentError::Timeout(limit)))
}
