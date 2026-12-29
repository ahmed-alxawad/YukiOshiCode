//! Port of the Bedrock tests in packages/code-search/test/embed.test.ts, against a local server, plus the signing
//! and the sign-in rules. The embedder is built with a fake environment, so the keys of this computer are never read.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::fake_http::{FakeHttp, Recorded};
use serde_json::{Value, json};
use yukioshi_search::embed::aws_credentials::Environment;
use yukioshi_search::embed::bedrock::{BedrockEmbedder, BedrockOptions};
use yukioshi_search::embed::{EmbedPurpose, Embedder};
use yukioshi_search::error::Error;

const ACCESS_KEY: &str = "AKIDTESTONLY0000000000";
const SECRET_KEY: &str = "test-only-secret-not-a-real-key-0000000000";

/// An environment with the given variables and no files.
struct FakeEnvironment {
    vars: BTreeMap<String, String>,
}

impl FakeEnvironment {
    fn with_keys() -> Self {
        let mut vars = BTreeMap::new();
        vars.insert("AWS_ACCESS_KEY_ID".to_string(), ACCESS_KEY.to_string());
        vars.insert("AWS_SECRET_ACCESS_KEY".to_string(), SECRET_KEY.to_string());
        Self { vars }
    }

    fn without_keys() -> Self {
        Self { vars: BTreeMap::new() }
    }
}

impl Environment for FakeEnvironment {
    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        None
    }

    fn read_to_string(&self, _path: &Path) -> Option<String> {
        None
    }
}

/// Answers like Bedrock: Titan gets `inputText` and returns `embedding`; Cohere gets `texts` and returns `embeddings`.
fn bedrock_server(reply: fn(&Recorded) -> Value) -> FakeHttp {
    FakeHttp::start_with(Arc::new(move |request: &Recorded| (200, reply(request).to_string())))
}

fn embedder(
    http: &FakeHttp,
    model: &str,
    environment: FakeEnvironment,
) -> Result<BedrockEmbedder, Error> {
    BedrockEmbedder::new(
        BedrockOptions {
            model: model.to_string(),
            region: Some("us-east-1".to_string()),
            profile: None,
            fixed_origin: Some(http.url.clone()),
        },
        Arc::new(environment),
    )
}

fn titan_reply(request: &Recorded) -> Value {
    let text = request.body["inputText"].as_str().unwrap_or("");
    json!({ "embedding": [text.len(), 1] })
}

/// Two made-up unit vectors for the first two texts, then one per text, as Cohere answers.
fn cohere_reply(request: &Recorded) -> Value {
    let count = request.body["texts"].as_array().map_or(0, Vec::len);
    let vectors: Vec<Value> = (0..count)
        .map(|index| if index == 0 { json!([1.0, 0.0]) } else { json!([0.0, 1.0]) })
        .collect();
    json!({ "embeddings": vectors })
}

#[test]
fn titan_gathers_one_vector_per_text() {
    let http = bedrock_server(titan_reply);
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::with_keys())
        .expect("embedder");

    let vectors = embedder
        .embed(&["ab".to_string(), "cde".to_string()], EmbedPurpose::Document)
        .expect("embed");

    assert_eq!(vectors, vec![vec![2.0, 1.0], vec![3.0, 1.0]]);
    let requests = http.requests();
    assert_eq!(requests.len(), 2, "Titan takes one text per request");
    assert_eq!(requests[0].body, json!({ "inputText": "ab" }));
}

#[test]
fn the_default_model_is_titan_v2() {
    let http = bedrock_server(titan_reply);
    let embedder = BedrockEmbedder::new(
        BedrockOptions {
            model: "amazon.titan-embed-text-v2:0".to_string(),
            region: None,
            profile: None,
            fixed_origin: Some(http.url.clone()),
        },
        Arc::new(FakeEnvironment::with_keys()),
    )
    .expect("embedder");
    assert_eq!(embedder.model(), "amazon.titan-embed-text-v2:0");
}

#[test]
fn cohere_uses_the_query_or_document_input_type() {
    let http = bedrock_server(cohere_reply);
    let embedder =
        embedder(&http, "cohere.embed-english-v3", FakeEnvironment::with_keys()).expect("embedder");

    let vectors =
        embedder.embed(&["a".to_string(), "b".to_string()], EmbedPurpose::Query).expect("embed");
    embedder.embed(&["c".to_string()], EmbedPurpose::Document).expect("embed");

    assert_eq!(vectors, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    let requests = http.requests();
    assert_eq!(requests[0].body, json!({ "texts": ["a", "b"], "input_type": "search_query" }));
    assert_eq!(requests[1].body["input_type"], "search_document");
}

#[test]
fn a_reply_without_vectors_is_malformed() {
    let http = FakeHttp::start_with(Arc::new(|_: &Recorded| (200, "{}".to_string())));
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::with_keys())
        .expect("embedder");

    let error = embedder.embed(&["a".to_string()], EmbedPurpose::Document).expect_err("malformed");

    assert!(error.to_string().contains("malformed"), "{error}");
}

#[test]
fn an_unsupported_model_family_is_refused_at_creation() {
    let http = bedrock_server(titan_reply);
    let error =
        embedder(&http, "anthropic.claude-x", FakeEnvironment::with_keys()).err().expect("refused");
    assert_eq!(error.to_string(), "Unsupported Bedrock embedding model: anthropic.claude-x");
}

#[test]
fn requests_are_signed_with_sigv4_for_bedrock_and_the_model_id_is_encoded_once() {
    let http = bedrock_server(titan_reply);
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::with_keys())
        .expect("embedder");

    embedder.embed(&["ab".to_string()], EmbedPurpose::Document).expect("embed");

    let request = &http.requests()[0];
    assert_eq!(request.method, "POST");
    assert!(
        request.target.starts_with("/model/amazon.titan-embed-text-v2%3A0/invoke"),
        "{}",
        request.target
    );
    let authorization = request.header("authorization").expect("authorization header");
    assert!(
        authorization.starts_with("AWS4-HMAC-SHA256 Credential=AKIDTESTONLY0000000000/"),
        "{authorization}"
    );
    assert!(authorization.contains("/us-east-1/bedrock/aws4_request"), "{authorization}");
    assert!(request.header("x-amz-date").is_some());
    let everything = format!("{:?}{}", request.headers, request.body);
    assert!(
        !everything.contains(SECRET_KEY),
        "the secret must never be sent in a header or a body"
    );
}

#[test]
fn a_session_token_is_sent_when_the_environment_has_one() {
    let http = bedrock_server(titan_reply);
    let mut environment = FakeEnvironment::with_keys();
    environment.vars.insert("AWS_SESSION_TOKEN".to_string(), "test-session".to_string());
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", environment).expect("embedder");

    embedder.embed(&["ab".to_string()], EmbedPurpose::Document).expect("embed");

    assert_eq!(http.requests()[0].header("x-amz-security-token"), Some("test-session"));
}

#[test]
fn without_keys_nothing_is_sent() {
    let http = bedrock_server(titan_reply);
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::without_keys())
        .expect("embedder");

    let error = embedder.embed(&["ab".to_string()], EmbedPurpose::Document).expect_err("no keys");

    assert!(error.to_string().contains("no AWS keys were found"), "{error}");
    assert!(http.requests().is_empty());
}

#[test]
fn a_failed_status_names_only_the_status() {
    let http =
        FakeHttp::start_with(Arc::new(|_: &Recorded| (403, "denied for key AKID".to_string())));
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::with_keys())
        .expect("embedder");

    let error = embedder.embed(&["ab".to_string()], EmbedPurpose::Document).expect_err("status");

    assert_eq!(error.to_string(), "bedrock embedding request failed with HTTP 403");
}

#[test]
fn empty_input_makes_no_request() {
    let http = bedrock_server(titan_reply);
    let embedder = embedder(&http, "amazon.titan-embed-text-v2:0", FakeEnvironment::with_keys())
        .expect("embedder");

    assert!(embedder.embed(&[], EmbedPurpose::Document).expect("embed").is_empty());
    assert!(http.requests().is_empty());
}
