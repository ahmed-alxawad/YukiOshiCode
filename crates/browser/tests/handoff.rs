//! The handoff to the user: while the user holds the browser, the model's calls and the client's effect
//! questions are refused without reading the page, the idle limit does not end it, and the profile
//! folder stays the same when the browser starts again. Headless only: no window is opened, the
//! headed start is checked by its launch arguments (see the program's tests).

use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use tokio::io::BufReader;
use yukioshi_agent_browser::contract::{EFFECT_METHOD, HANDOFF_METHOD};
use yukioshi_agent_browser::mcp::{self, HELD_TEXT, Served};
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_supervisor::Supervisor;

fn headless_options() -> Options {
    Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    }
}

/// A new state folder for one test. The test removes it at the end.
fn state_folder(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("yukioshi-handoff-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("the state folder is made");
    folder
}

#[tokio::test]
async fn a_held_browser_refuses_calls_and_effect_questions_and_reads_nothing() {
    let state = state_folder("held");
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let mut browser =
        Browser::start(&supervisor, &state, headless_options()).await.expect("a headless browser");

    // The user takes the browser over: the program answers and asks to restart the browser held.
    let take = format!(
        "{}\n",
        json!({"jsonrpc": "2.0", "id": 1, "method": HANDOFF_METHOD, "params": {"held": true}})
    );
    let mut output = Vec::new();
    let served =
        mcp::serve_session(BufReader::new(take.as_bytes()), &mut output, &mut browser, None, false)
            .await
            .expect("the handoff is served");
    assert_eq!(served, Served::Handoff { hold: true });
    let answer: serde_json::Value =
        serde_json::from_slice(output.trim_ascii_end()).expect("one answer line");
    assert_eq!(answer["result"]["held"], true);

    // While held, a model call and an effect question are refused with the held text. The page is
    // not read: a read call would otherwise answer with the page's outline.
    let requests = format!(
        "{}\n{}\n",
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": "read", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": EFFECT_METHOD,
               "params": {"name": "click", "arguments": {}}}),
    );
    let mut output = Vec::new();
    let served = mcp::serve_session(
        BufReader::new(requests.as_bytes()),
        &mut output,
        &mut browser,
        None,
        true,
    )
    .await
    .expect("the held requests are served");
    assert_eq!(served, Served::Ended);
    let text = String::from_utf8(output).expect("utf-8 answers");
    let mut lines = text.lines();
    let call: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(call["result"]["isError"], true);
    assert_eq!(call["result"]["content"][0]["text"], HELD_TEXT);
    let effect: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(effect["error"]["message"], HELD_TEXT);
    assert!(lines.next().is_none());

    browser.close().await.expect("the browser ends");
    let _ = std::fs::remove_dir_all(&state);
}

#[tokio::test]
async fn a_held_browser_is_not_ended_for_being_idle() {
    let state = state_folder("idle");
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let mut browser =
        Browser::start(&supervisor, &state, headless_options()).await.expect("a headless browser");

    // No request comes and the input stays open. Without a hold the idle limit ends the loop.
    let (_writer, reader) = tokio::io::duplex(64);
    let limit = Some(Duration::from_millis(100));
    let idle = mcp::serve_session(BufReader::new(reader), Vec::new(), &mut browser, limit, false)
        .await
        .expect("the loop ends");
    assert_eq!(idle, Served::Idle);

    // Held, the same wait goes on past the limit: nothing ends the browser while the user has it.
    let (_writer, reader) = tokio::io::duplex(64);
    let waited = tokio::time::timeout(
        Duration::from_millis(800),
        mcp::serve_session(BufReader::new(reader), Vec::new(), &mut browser, limit, true),
    )
    .await;
    assert!(waited.is_err(), "a held browser must not end for being idle");

    browser.close().await.expect("the browser ends");
    let _ = std::fs::remove_dir_all(&state);
}

#[tokio::test]
async fn a_kept_folder_keeps_the_profile_for_the_browser_that_starts_next() {
    let state = state_folder("kept");
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let browser =
        Browser::start(&supervisor, &state, headless_options()).await.expect("a headless browser");
    let folder = browser.folder().to_path_buf();
    // A file in the profile stands for the sign-ins and cookies of the session.
    let profile = folder.join("profile");
    std::fs::create_dir_all(&profile).expect("the profile folder");
    std::fs::write(profile.join("session-marker"), b"kept").expect("the marker is written");
    // A grant made at run time is among the grants the next browser gets.
    browser.grant_local("127.0.0.1", 18080).expect("the address is granted");
    assert!(browser.granted_addresses().contains(&("127.0.0.1".to_string(), 18080)));

    let granted = browser.granted_addresses();
    let kept = browser.stop_keeping_folder().await.expect("the browser stops");
    assert_eq!(kept, folder);
    assert_eq!(std::fs::read(profile.join("session-marker")).expect("kept"), b"kept");
    assert!(granted.contains(&("127.0.0.1".to_string(), 18080)));

    // The next browser starts in the same folder: the profile is not swept away.
    let next = Browser::start_in_folder(&supervisor, kept, headless_options())
        .await
        .expect("a browser starts in the kept folder");
    assert_eq!(next.folder(), folder.as_path());
    assert_eq!(std::fs::read(profile.join("session-marker")).expect("kept"), b"kept");
    next.close().await.expect("the browser ends");
    let _ = std::fs::remove_dir_all(&state);
}
