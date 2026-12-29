//! Port of packages/code-search/test/engine.test.ts. The embedder and the store are in memory; the folders are
//! temporary, and the git settings come from a temporary home folder.

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::Sandbox;
use common::engine_fakes::{FakeEmbedder, MemoryStore};
use yukioshi_search::embed::{EmbedPurpose, Embedder};
use yukioshi_search::engine::{CodeSearch, CodeSearchOptions, State, Status, plan_batches};
use yukioshi_search::limits::{
    ProviderLimits, default_min_score, limits_for, truncate_for_embedding,
};
use yukioshi_search::store::VectorStore;
use yukioshi_search::types::Chunk;

struct Harness {
    sandbox: Sandbox,
    embedder: Arc<FakeEmbedder>,
    store: Arc<MemoryStore>,
}

impl Harness {
    fn new() -> Self {
        let sandbox = Sandbox::new();
        write(&sandbox.root, "src/a.ts", "export const alpha = 1\n");
        write(&sandbox.root, "src/b.ts", "export const beta = 2\n");
        Self {
            sandbox,
            embedder: Arc::new(FakeEmbedder::default()),
            store: Arc::new(MemoryStore::default()),
        }
    }

    fn engine_with(&self, embedder: Arc<FakeEmbedder>, options: CodeSearchOptions) -> CodeSearch {
        let options = CodeSearchOptions {
            extensions: options.extensions.or(Some(vec![".ts".to_string()])),
            watch: options.watch.or(Some(false)),
            retry_delay: options.retry_delay.or(Some(Duration::ZERO)),
            git_env: Some(self.sandbox.env()),
            ..options
        };
        let embedder: Arc<dyn Embedder + Send + Sync> = embedder;
        let store: Arc<dyn VectorStore + Send + Sync> = Arc::clone(&self.store) as _;
        CodeSearch::new(self.sandbox.root.clone(), embedder, store, options).expect("engine")
    }

    /// Creates an engine with the harness's embedder and store.
    fn default_engine(&self, options: CodeSearchOptions) -> CodeSearch {
        self.engine_with(Arc::clone(&self.embedder), options)
    }

    fn paths(&self) -> Vec<String> {
        self.store.files.lock().expect("files").keys().cloned().collect()
    }

    fn texts_sent(&self, embedder: &FakeEmbedder) -> String {
        embedder
            .calls
            .lock()
            .expect("calls")
            .iter()
            .flat_map(|call| call.texts.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("write");
}

fn status(state: State, message: &str, processed: usize, total: usize) -> Status {
    Status { state, message: message.to_string(), processed_files: processed, total_files: total }
}

#[test]
fn indexes_every_file_and_reports_the_indexed_state() {
    let h = Harness::new();
    let engine = h.default_engine(CodeSearchOptions::default());

    engine.start().expect("start");

    assert_eq!(h.paths(), ["src/a.ts", "src/b.ts"]);
    assert_eq!(engine.status(), status(State::Indexed, "", 2, 2));
    engine.dispose().expect("dispose");
}

#[test]
fn skips_files_whose_content_hash_is_already_stored() {
    let h = Harness::new();
    h.default_engine(CodeSearchOptions::default()).start().expect("first");

    let second = Arc::new(FakeEmbedder::default());
    let engine = h.engine_with(Arc::clone(&second), CodeSearchOptions::default());
    engine.start().expect("second");

    assert!(second.calls.lock().expect("calls").is_empty());
    assert_eq!(engine.status().processed_files, 2);
    engine.dispose().expect("dispose");
}

#[test]
fn re_embeds_only_the_file_whose_content_changed() {
    let h = Harness::new();
    h.default_engine(CodeSearchOptions::default()).start().expect("first");
    write(&h.sandbox.root, "src/b.ts", "export const beta = 3000\n");

    let embedder = Arc::new(FakeEmbedder::default());
    h.engine_with(Arc::clone(&embedder), CodeSearchOptions::default()).start().expect("second");

    let sent = h.texts_sent(&embedder);
    assert!(sent.contains("beta = 3000"));
    assert!(!sent.contains("alpha"));
}

#[test]
fn removes_stored_files_that_no_longer_exist() {
    let h = Harness::new();
    h.default_engine(CodeSearchOptions::default()).start().expect("first");
    fs::remove_file(h.sandbox.root.join("src/a.ts")).expect("remove");

    h.default_engine(CodeSearchOptions::default()).start().expect("second");

    assert_eq!(h.paths(), ["src/b.ts"]);
}

#[test]
fn records_an_embedder_failure_as_the_error_state_and_returns_it() {
    let h = Harness::new();
    let embedder = Arc::new(FakeEmbedder::default());
    *embedder.failure.lock().expect("failure") = Some("provider unreachable".to_string());
    let engine =
        h.engine_with(embedder, CodeSearchOptions { retries: Some(0), ..Default::default() });

    let error = engine.start().expect_err("failure");

    assert_eq!(error.to_string(), "provider unreachable");
    assert_eq!(engine.status().state, State::Error);
    assert_eq!(engine.status().message, "provider unreachable");
    engine.dispose().expect("dispose");
}

#[test]
fn embeds_the_query_with_the_query_purpose_and_caps_the_limit() {
    let h = Harness::new();
    let embedder = Arc::new(FakeEmbedder::default());
    let engine = h.engine_with(
        Arc::clone(&embedder),
        CodeSearchOptions { max_results: Some(5), ..Default::default() },
    );
    engine.start().expect("start");

    engine.search("where is alpha", 500).expect("search");

    let last = embedder.calls.lock().expect("calls").last().cloned().expect("a call");
    assert_eq!(last.texts, ["where is alpha"]);
    assert_eq!(last.purpose, EmbedPurpose::Query);
    let options = h.store.last_search.lock().expect("search").expect("searched");
    assert_eq!(options.limit, 5);
    assert_eq!(options.min_score, 0.4);
    engine.dispose().expect("dispose");
}

#[test]
fn notifies_status_listeners_until_they_unsubscribe() {
    let h = Harness::new();
    let engine = h.default_engine(CodeSearchOptions::default());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let subscription =
        engine.on_status(move |status| sink.lock().expect("seen").push(status.clone()));

    engine.start().expect("start");
    let count = seen.lock().expect("seen").len();
    drop(subscription);
    engine.dispose().expect("dispose");

    assert!(count > 0);
    assert_eq!(seen.lock().expect("seen").last().map(|s| s.state), Some(State::Indexed));
}

#[test]
fn dispose_closes_the_store_and_start_is_idempotent() {
    let h = Harness::new();
    let engine = h.default_engine(CodeSearchOptions::default());

    engine.start().expect("first");
    engine.start().expect("second");
    engine.dispose().expect("dispose");

    assert!(h.store.closed.load(Ordering::SeqCst));
    assert_eq!(h.store.files.lock().expect("files").len(), 2);
}

#[test]
fn a_failed_start_is_tried_again_by_the_next_start_call() {
    let h = Harness::new();
    let embedder = Arc::new(FakeEmbedder::default());
    *embedder.failure.lock().expect("failure") = Some("provider unreachable".to_string());
    let engine = h.engine_with(
        Arc::clone(&embedder),
        CodeSearchOptions { retries: Some(0), ..Default::default() },
    );
    assert!(engine.start().is_err());
    assert_eq!(engine.status().state, State::Error);

    *embedder.failure.lock().expect("failure") = None;
    engine.start().expect("second start");

    assert_eq!(engine.status().state, State::Indexed);
    assert_eq!(h.store.files.lock().expect("files").len(), 2);
    engine.dispose().expect("dispose");
}

#[test]
fn uses_a_per_model_default_minimum_score_when_none_is_given() {
    let h = Harness::new();
    let engine = h.default_engine(CodeSearchOptions::default());
    engine.start().expect("start");
    engine.search("q", 5).expect("search");

    assert_eq!(h.store.last_search.lock().expect("search").expect("searched").min_score, 0.4);
    engine.dispose().expect("dispose");
    assert_eq!(default_min_score("codestral-embed-2505"), 0.3);
    assert_eq!(default_min_score("gemini-embedding-001"), 0.35);
}

#[test]
fn indexes_several_files_at_once_without_embedding_any_file_twice() {
    let h = Harness::new();
    write(&h.sandbox.root, "src/c.ts", "export const gamma = 3\n");
    let embedder = Arc::new(FakeEmbedder::default());
    let engine = h.engine_with(
        Arc::clone(&embedder),
        CodeSearchOptions { file_concurrency: Some(2), ..Default::default() },
    );

    engine.start().expect("start");

    assert_eq!(embedder.calls.lock().expect("calls").len(), 3);
    assert_eq!(engine.status(), status(State::Indexed, "", 3, 3));
    engine.dispose().expect("dispose");
}

#[test]
fn batches_by_item_count_and_provider_token_budget() {
    let chunk = |text: &str| Chunk {
        path: "a.ts".to_string(),
        start_line: 1,
        end_line: 1,
        text: text.to_string(),
    };
    let big = chunk(&"x".repeat(3 * 600));
    let budget = ProviderLimits { max_tokens_per_batch: 1000.0, max_tokens_per_item: 8191.0 };
    let chunks = [chunk("a"), chunk("b"), chunk("c"), big.clone(), big];

    let sizes: Vec<usize> =
        plan_batches(&chunks, 10, budget).iter().map(|batch| batch.len()).collect();
    assert_eq!(sizes, [4, 1]);

    let three = [chunk("a"), chunk("b"), chunk("c")];
    let by_count: Vec<usize> =
        plan_batches(&three, 2, limits_for(Some(yukioshi_search::types::ProviderName::Openai)))
            .iter()
            .map(|batch| batch.len())
            .collect();
    assert_eq!(by_count, [2, 1]);
}

#[test]
fn truncates_over_long_text_only_for_embedding_rounding_tokens_up() {
    assert_eq!(truncate_for_embedding("abcdefgh", 2.0), "abcdef");
    assert_eq!(truncate_for_embedding("abc", 1.0), "abc");
}
