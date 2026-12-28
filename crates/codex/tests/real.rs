//! One tiny turn with the installed `codex`, through the real process. It uses the user's Codex account,
//! so it is ignored by default. Run it on purpose:
//! `CODEX_PROGRAM=/path/to/codex cargo test -p yukioshi-agent-codex --test real -- --ignored --nocapture`

use std::{path::PathBuf, sync::Arc, time::Duration};

use yukioshi_agent_codex::CodexAdapter;
use yukioshi_agent_protocol::{
    Adapter, EventBody, Outcome, Policy, SendMode, SessionSpec, testing::PlainSpawner,
};

const PATIENCE: Duration = Duration::from_secs(180);

#[tokio::test]
#[ignore = "uses the user's Codex account"]
async fn one_tiny_turn_with_the_installed_codex() {
    let program = std::env::var_os("CODEX_PROGRAM")
        .map(PathBuf::from)
        .expect("set CODEX_PROGRAM: a real program is never looked up");
    let folder = tempfile::tempdir().unwrap_or_else(|error| panic!("no temporary folder: {error}"));
    let adapter = CodexAdapter::new(Arc::new(PlainSpawner), program);

    let info = adapter.probe().await.unwrap_or_else(|error| panic!("probe failed: {error}"));
    assert!(info.version.is_some(), "no version: {info:?}");

    let (tx, mut rx) = tokio::sync::mpsc::channel(256);
    let spec = SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: folder.path().to_path_buf(),
        model: Some("gpt-6-luna".into()),
        effort: Some("low".into()),
        policy: Policy::default(),
        output_schema: None,
        resume: None,
        instructions: None,
        job_tools: None,
    };
    let session =
        adapter.open(spec, tx).await.unwrap_or_else(|error| panic!("open failed: {error}"));
    session
        .send("Reply with exactly one word: kestrel", SendMode::Queue)
        .await
        .unwrap_or_else(|error| panic!("send failed: {error}"));

    let mut reply = String::new();
    let outcome = tokio::time::timeout(PATIENCE, async {
        while let Some(event) = rx.recv().await {
            match event.body {
                EventBody::Message { text } => reply = text,
                EventBody::TurnEnd(end) => return Some(end.outcome),
                _ => {}
            }
        }
        None
    })
    .await
    .unwrap_or_else(|_| panic!("the turn did not end within {PATIENCE:?}"));
    assert_eq!(outcome, Some(Outcome::Done));
    assert!(reply.to_lowercase().contains("kestrel"), "unexpected reply");

    let usage = adapter.usage().await.unwrap_or_else(|error| panic!("usage failed: {error}"));
    assert!(!usage.windows.is_empty());
    adapter.shutdown().await;
}
