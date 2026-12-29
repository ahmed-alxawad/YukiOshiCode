//! The application against a buffer and a small fake service: keys and their
//! layers, the mouse, resizing, the client and the event stream.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Map, Value, json};
use yukioshi_tui::app::client::{Client, ClientError};
use yukioshi_tui::app::{Action, App, run};
use yukioshi_tui::keys::Keybinds;
use yukioshi_tui::theme::{Mode, ThemeRegistry};
use yukioshi_tui::view::ViewStyle;
use yukioshi_tui::view::model::{Message, Part};

const SESSION: &str = "ses_fixture";

fn app_with(overrides: Value) -> App {
    let theme = ThemeRegistry::new()
        .and_then(|registry| registry.load("yukioshi", Mode::Dark, false))
        .expect("theme loads")
        .theme;
    let overrides = overrides.as_object().cloned().unwrap_or_else(Map::new);
    let keys = Keybinds::resolve(&overrides, true).expect("keys resolve");
    App::new(ViewStyle::from_theme(&theme), keys, SESSION, None, (60, 20))
}

fn app() -> App {
    app_with(json!({}))
}

/// An app whose transcript is much longer than the screen.
fn long_app(mut app: App) -> App {
    let messages: Vec<Value> = (0..60)
        .map(|number| {
            json!({ "id": format!("msg_{number}"), "type": "user",
                "text": format!("message number {number}") })
        })
        .collect();
    app.transcript.load(&messages, &mut app.view);
    screen(&mut app);
    app
}

fn screen(app: &mut App) -> Vec<String> {
    let size = (60, 20);
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).expect("test terminal");
    terminal.draw(|frame| app.draw(frame)).expect("draws");
    let buffer = terminal.backend().buffer();
    (0..size.1).map(|y| (0..size.0).map(|x| buffer[(x, y)].symbol()).collect::<String>()).collect()
}

fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers, at: u64) -> Vec<Action> {
    app.handle(&Event::Key(KeyEvent::new(code, modifiers)), at)
}

fn key(app: &mut App, code: KeyCode) -> Vec<Action> {
    press(app, code, KeyModifiers::NONE, 0)
}

fn control(app: &mut App, letter: char) -> Vec<Action> {
    press(app, KeyCode::Char(letter), KeyModifiers::CONTROL, 0)
}

fn type_text(app: &mut App, text: &str) {
    for letter in text.chars() {
        let shift = if letter.is_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
        press(app, KeyCode::Char(letter), shift, 0);
    }
}

#[test]
fn typing_edits_the_prompt_and_return_submits_it() {
    let mut app = app();
    type_text(&mut app, "Hello World");
    assert_eq!(app.editor.text(), "Hello World");
    assert!(screen(&mut app).iter().any(|row| row.contains("┃  Hello World")));
    let actions = key(&mut app, KeyCode::Enter);
    let expected = Action::Submit { text: "Hello World".to_owned(), files: Vec::new() };
    assert_eq!(actions, vec![expected]);
    assert_eq!(app.editor.text(), "");
    assert!(key(&mut app, KeyCode::Enter).is_empty(), "an empty prompt is not sent");
}

#[test]
fn control_c_clears_a_prompt_and_quits_from_an_empty_one() {
    let mut app = app();
    type_text(&mut app, "draft");
    assert!(control(&mut app, 'c').is_empty());
    assert_eq!(app.editor.text(), "");
    assert_eq!(control(&mut app, 'c'), vec![Action::Quit]);
    assert_eq!(control(&mut app, 'd'), vec![Action::Quit]);
    // With text, control and d deletes forward instead.
    type_text(&mut app, "ab");
    control(&mut app, 'a');
    assert!(control(&mut app, 'd').is_empty());
    assert_eq!(app.editor.text(), "b");
}

#[test]
fn the_leader_sequence_reaches_a_global_command() {
    let mut app = app();
    assert!(control(&mut app, 'x').is_empty());
    assert_eq!(key(&mut app, KeyCode::Char('q')), vec![Action::Quit]);
    assert_eq!(app.editor.text(), "");
}

/// The TypeScript keymap reads an uppercase letter in a binding as the plain
/// letter (`golden/keys/parse.json.gz`); a shifted letter needs `shift+`.
#[test]
fn an_uppercase_binding_is_the_plain_letter_as_in_the_typescript_app() {
    let mut app = app_with(json!({ "app.exit": "Q" }));
    press(&mut app, KeyCode::Char('Q'), KeyModifiers::SHIFT, 0);
    assert_eq!(app.editor.text(), "Q");
    app.editor.set_text("");
    assert_eq!(key(&mut app, KeyCode::Char('q')), vec![Action::Quit]);

    let mut app = app_with(json!({ "app.exit": "shift+q" }));
    // A terminal without the newer protocol sends the letter without a modifier.
    assert_eq!(key(&mut app, KeyCode::Char('Q')), vec![Action::Quit]);
}

#[test]
fn home_end_and_paging_move_the_transcript_as_the_default_keys_say() {
    let mut app = long_app(app());
    let bottom = app.view.top();
    key(&mut app, KeyCode::Home);
    screen(&mut app);
    assert_eq!(app.view.top(), 0);
    key(&mut app, KeyCode::End);
    screen(&mut app);
    assert_eq!(app.view.top(), bottom);
    type_text(&mut app, "abc");
    key(&mut app, KeyCode::PageUp);
    assert!(app.view.top() < bottom, "paging works with text in the prompt");
    assert_eq!(app.editor.text(), "abc");
}

#[test]
fn escape_interrupts_a_running_session_only_when_pressed_twice_in_time() {
    let mut app = app();
    let escape = |app: &mut App, at| press(app, KeyCode::Esc, KeyModifiers::NONE, at);
    assert!(escape(&mut app, 0).is_empty());
    assert!(escape(&mut app, 1).is_empty(), "nothing runs");
    app.transcript.running = true;
    assert!(escape(&mut app, 100).is_empty());
    assert!(escape(&mut app, 6_000).is_empty(), "the first press is too old");
    assert_eq!(escape(&mut app, 6_100), vec![Action::Interrupt]);
}

#[test]
fn the_wheel_scrolls_and_the_scrollbar_jumps() {
    let mut app = long_app(app_with(json!({ "session.toggle.scrollbar": "ctrl+s" })));
    let bottom = app.view.top();
    let mouse = |kind, column, row| {
        Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE })
    };
    app.handle(&mouse(MouseEventKind::ScrollUp, 1, 1), 0);
    screen(&mut app);
    assert_eq!(app.view.top(), bottom - 3);
    let click = MouseEventKind::Down(MouseButton::Left);
    app.handle(&mouse(click, 59, 0), 0);
    screen(&mut app);
    assert_eq!(app.view.top(), bottom - 3, "there is no scrollbar yet");
    control(&mut app, 's');
    app.handle(&mouse(click, 59, 0), 0);
    screen(&mut app);
    assert_eq!(app.view.top(), 0);
    app.handle(&mouse(MouseEventKind::Drag(MouseButton::Left), 59, 11), 0);
    screen(&mut app);
    assert!(app.view.is_sticky() || app.view.top() > 0);
}

#[test]
fn a_resize_keeps_the_prompt_at_the_bottom() {
    let mut app = long_app(app());
    type_text(&mut app, &"word ".repeat(30));
    app.handle(&Event::Resize(30, 12), 0);
    let mut terminal = Terminal::new(TestBackend::new(30, 12)).expect("test terminal");
    terminal.draw(|frame| app.draw(frame)).expect("draws");
    let buffer = terminal.backend().buffer();
    // A screen of twelve rows holds five rows of text in the box.
    let barred: Vec<u16> = (0..12).filter(|&y| buffer[(2, y)].symbol() == "┃").collect();
    assert_eq!(barred.last(), Some(&8));
    assert!(barred.len() >= 8);
}

#[test]
fn a_permission_question_takes_the_keys_until_it_is_answered() {
    let mut app = app();
    let asked = json!({
        "type": "permission.asked",
        "data": { "id": "per_1", "action": "shell", "resources": ["make"], "save": ["make *"] },
    });
    assert!(app.apply(&asked));
    assert!(screen(&mut app).iter().any(|row| row.contains("Permission required")));
    type_text(&mut app, "x");
    assert!(key(&mut app, KeyCode::Right).is_empty());
    assert!(screen(&mut app).iter().any(|row| row.contains("- make *")));
    let answer = key(&mut app, KeyCode::Enter);
    let request = "per_1".to_owned();
    assert_eq!(answer, [Action::Reply { request, decision: "always" }]);
    assert!(!screen(&mut app).iter().any(|row| row.contains("Permission required")));

    app.apply(&asked);
    let request = "per_1".to_owned();
    assert_eq!(key(&mut app, KeyCode::Esc), [Action::Reply { request, decision: "reject" }]);

    app.apply(&asked);
    let replied = json!({ "type": "permission.replied", "data": { "requestID": "per_1" } });
    assert!(app.apply(&replied), "answered elsewhere");
    assert!(!screen(&mut app).iter().any(|row| row.contains("Permission required")));
}

#[test]
fn leaving_restores_the_terminal() {
    let mut written = Vec::new();
    run::restore(&mut written).expect("writes");
    let written = String::from_utf8(written).expect("escape codes are text");
    // The alternate screen, the mouse, bracketed paste and the cursor.
    for code in ["\x1b[?1049l", "\x1b[?1000l", "\x1b[?2004l", "\x1b[?25h"] {
        assert!(written.contains(code), "{code:?} is missing from {written:?}");
    }
}

/// One request the fake service took.
#[derive(Debug)]
struct Request {
    line: String,
    authorization: String,
    body: String,
}

/// A service that answers the routes the application uses and records them.
fn fake_service() -> (String, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (seen, requests) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("connection");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("request line");
            let (mut authorization, mut length) = (String::new(), 0);
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).expect("header");
                let Some((name, value)) = header.trim().split_once(": ") else { break };
                match name {
                    "Authorization" => authorization = value.to_owned(),
                    "Content-Length" => length = value.parse().expect("length"),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let line = line.trim().to_owned();
            let answer = answer_to(&line);
            let body = String::from_utf8(body).expect("text body");
            let _ = seen.send(Request { line, authorization, body });
            stream.write_all(answer.as_bytes()).expect("answer");
        }
    });
    (url, requests)
}

fn answer_to(line: &str) -> String {
    let plain = |status: &str, body: &str| {
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    };
    if line.starts_with("GET /api/event ") {
        let chunks: String = events()
            .iter()
            .map(|event| {
                let text = format!("data: {event}\n\n");
                format!("{:x}\r\n{text}\r\n", text.len())
            })
            .collect();
        return format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}0\r\n\r\n");
    }
    if line.contains("/message?") {
        let data = json!({ "data": [
            { "id": "msg_1", "type": "user", "text": "earlier question" },
            { "id": "msg_2", "type": "assistant", "agent": "build",
              "model": { "providerID": "fixture", "id": "fixture" },
              "time": { "created": 0, "completed": 1500 },
              "content": [{ "type": "text", "text": "earlier answer" }] },
        ] });
        return plain("200 OK", &data.to_string());
    }
    if line.starts_with("POST /api/session/ses_fixture/") {
        return plain("200 OK", "{}");
    }
    plain("404 Not Found", "")
}

fn events() -> Vec<Value> {
    let event = |kind: &str, data: Value| {
        let mut data = data;
        data["sessionID"] = json!(SESSION);
        json!({ "id": "evt", "created": 2000, "type": kind, "data": data })
    };
    let turn = |mut data: Value| {
        data["assistantMessageID"] = json!("msg_4");
        data
    };
    vec![
        event(
            "session.inbox.enqueued",
            json!({ "inboxID": "msg_3",
            "item": { "type": "user", "payload": { "text": "new question" } } }),
        ),
        event("session.inbox.delivered", json!({ "inboxID": "msg_3" })),
        event("session.execution.started", json!({})),
        event(
            "session.step.started",
            turn(json!({ "agent": "build",
            "model": { "providerID": "fixture", "id": "fixture" } })),
        ),
        event("session.text.started", turn(json!({ "ordinal": 0 }))),
        event("session.text.delta", turn(json!({ "ordinal": 0, "delta": "streamed " }))),
        event("session.text.delta", turn(json!({ "ordinal": 0, "delta": "answer" }))),
        event("session.tool.input.started", turn(json!({ "id": "call_1", "name": "shell" }))),
        event(
            "session.tool.called",
            turn(json!({ "id": "call_1",
            "input": { "command": "make check" } })),
        ),
        event(
            "session.tool.success",
            turn(json!({ "id": "call_1",
            "content": [{ "type": "text", "text": "all good" }] })),
        ),
        // Another session's text must not show up.
        json!({ "type": "session.text.delta", "data": { "sessionID": "ses_other",
            "assistantMessageID": "msg_4", "ordinal": 0, "delta": "WRONG" } }),
        event("session.step.ended", turn(json!({}))),
    ]
}

#[test]
fn the_client_loads_a_session_follows_events_and_sends_prompts() {
    let (url, requests) = fake_service();
    let client = Client::new(&url, Some("secret")).expect("address");
    let mut app = app();
    let messages = client.messages(SESSION).expect("messages");
    app.transcript.load(&messages, &mut app.view);
    client
        .events(&mut |event| {
            app.transcript.apply(&event, &mut app.view);
            true
        })
        .expect("events");
    assert!(app.transcript.running);
    assert_eq!(app.view.message_count(), 4);
    assert_eq!(app.view.message(2), Some(&Message::User { text: "new question".to_owned() }));
    let Some(Message::Assistant(turn)) = app.view.message(3) else {
        panic!("the streamed turn is missing");
    };
    assert_eq!(turn.parts[0], Part::Text("streamed answer".to_owned()));
    assert_eq!(turn.parts.len(), 2);
    let shown = screen(&mut app).join("\n");
    assert!(shown.contains("streamed answer") && shown.contains("all good"), "{shown}");
    assert!(!shown.contains("WRONG"));

    client.prompt(SESSION, "a \"quoted\" line\nand another", &[]).expect("prompt");
    client.interrupt(SESSION).expect("interrupt");
    assert!(matches!(client.messages("ses_missing"), Ok(_) | Err(ClientError::Status(_))));
    let seen: Vec<Request> = requests.try_iter().collect();
    assert!(seen.iter().all(|request| request.authorization == "Basic eXVraW9zaGk6c2VjcmV0"));
    assert_eq!(seen[0].line, "GET /api/session/ses_fixture/message?order=asc&limit=10000 HTTP/1.1");
    assert_eq!(seen[2].line, "POST /api/session/ses_fixture/prompt HTTP/1.1");
    let body: Value = serde_json::from_str(&seen[2].body).expect("json body");
    assert_eq!(body, json!({ "text": "a \"quoted\" line\nand another" }));
    assert_eq!(seen[3].line, "POST /api/session/ses_fixture/interrupt HTTP/1.1");
}

#[test]
fn the_client_takes_only_plain_local_addresses() {
    assert!(Client::new("https://example.com", None).is_err());
    assert!(Client::new("http://host:1/path", None).is_err());
}

#[test]
fn a_reply_is_posted_and_an_id_with_other_characters_is_refused() {
    let (url, requests) = fake_service();
    let client = Client::new(&url, Some("secret")).expect("address");
    client.reply("ses_fixture", "per_1", "once").expect("sent");
    let request = requests.recv().expect("request");
    assert_eq!(request.line, "POST /api/session/ses_fixture/permission/per_1/reply HTTP/1.1");
    assert_eq!(request.body, r#"{"decision":"once"}"#);
    assert!(client.reply("ses_fixture", "per_1 HTTP/1.1", "once").is_err());
}
