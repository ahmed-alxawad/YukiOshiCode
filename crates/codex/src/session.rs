//! One Codex session (a thread) as the contract sees it.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde_json::json;
use yukioshi_agent_protocol::{AgentError, Answer, EventBody, SendMode, Session};

use crate::{
    hub::Hub,
    requests,
    route::{self, Dispatch, Route, Turn},
};

pub struct CodexSession {
    hub: Arc<Hub>,
    route: Arc<Route>,
}

impl CodexSession {
    pub fn new(hub: Arc<Hub>, route: Arc<Route>) -> Self {
        Self { hub, route }
    }

    fn thread(&self) -> &str {
        &self.route.thread
    }

    fn ensure_open(&self) -> Result<(), AgentError> {
        if self.hub.is_open(self.thread()) {
            Ok(())
        } else {
            Err(AgentError::Exited("this session has ended".into()))
        }
    }

    async fn steer(&self, text: &str, turn: String) -> Result<(), AgentError> {
        let conn = self.hub.current_connection()?;
        let params = json!({
            "threadId": self.thread(),
            "expectedTurnId": turn,
            "input": [{"type": "text", "text": text}],
        });
        match conn.call("turn/steer", params, self.hub.rpc_timeout()).await {
            Ok(_) => Ok(()),
            Err(error) => {
                // The turn may have ended while the message was on its way. Then it starts a new turn.
                let start = {
                    let mut st = self.route.state();
                    (st.turn == Turn::Idle).then(|| route::begin_turn(&mut st))
                };
                match start {
                    Some(start) => self.hub.start_turn(&self.route, text, start).await,
                    None => Err(error),
                }
            }
        }
    }
}

#[async_trait]
impl Session for CodexSession {
    fn native_session_id(&self) -> Option<String> {
        Some(self.thread().to_string())
    }

    async fn send(&self, text: &str, mode: SendMode) -> Result<(), AgentError> {
        self.ensure_open()?;
        let dispatch = {
            let mut st = self.route.state();
            Route::dispatch(&mut st, mode, text)?
        };
        if let Some(notice) = route::steer_notice(mode, &dispatch) {
            self.route.emit(vec![notice]).await;
        }
        match dispatch {
            Dispatch::Queued => Ok(()),
            Dispatch::StartTurn(start) => self.hub.start_turn(&self.route, text, start).await,
            Dispatch::Steer(turn) => self.steer(text, turn).await,
        }
    }

    async fn answer(&self, request_id: &str, answer: Answer) -> Result<(), AgentError> {
        self.ensure_open()?;
        let result = requests::decision_result(&answer)?;
        let conn = self.hub.current_connection()?;
        let open = self.route.state().open.remove(request_id);
        let Some(open) = open else {
            return Err(AgentError::Protocol(format!(
                "no open request {request_id}; it was answered or it ended"
            )));
        };
        conn.reply(open.server_id, result);
        let body = EventBody::RequestClosed { id: request_id.to_string(), answer: Some(answer) };
        self.route.emit(vec![route::event(body, open.parent_tool)]).await;
        Ok(())
    }

    async fn interrupt(&self) -> Result<(), AgentError> {
        let turn = {
            let st = self.route.state();
            match &st.turn {
                Turn::Active(id) => id.clone(),
                Turn::Starting(_) => {
                    return Err(AgentError::Protocol(
                        "the turn is still starting; interrupt again in a moment".into(),
                    ));
                }
                Turn::Idle => return Ok(()),
            }
        };
        let conn = self.hub.current_connection()?;
        let params = json!({"threadId": self.thread(), "turnId": turn});
        conn.call("turn/interrupt", params, self.hub.rpc_timeout()).await.map(|_| ())
    }

    async fn close(&self, grace: Duration) -> Result<(), AgentError> {
        let result = match self.hub.current_connection() {
            Ok(conn) => conn
                .call("thread/unsubscribe", json!({"threadId": self.thread()}), grace)
                .await
                .map(|_| ()),
            Err(_) => Ok(()),
        };
        self.hub.release(self.thread());
        let body = EventBody::Exit { code: None, reason: Some("closed".into()) };
        self.route.emit(vec![route::event(body, None)]).await;
        result
    }
}
