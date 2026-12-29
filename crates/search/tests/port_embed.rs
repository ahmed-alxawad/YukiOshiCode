//! Port of the non-Bedrock embedding tests in packages/code-search/test/embed.test.ts, against a local server.
//! The hosted providers are pointed at the server with `fixed_origin`; nothing reaches the network.

mod common;

use std::cell::Cell;
use std::time::Duration;

use common::fake_http::FakeHttp;
use serde_json::json;
use yukioshi_search::embed::retry::with_retries;
use yukioshi_search::embed::{
    EmbedPurpose, EmbedderConfig, EmbedderOptions, create_embedder, resolve_compatible_url,
};
use yukioshi_search::types::ProviderName;

fn config(provider: ProviderName) -> EmbedderConfig {
    EmbedderConfig {
        provider,
        model: None,
        api_key: None,
        base_url: None,
        specific_provider: None,
        region: None,
        profile: None,
    }
}

fn with_key(provider: ProviderName, key: &str) -> EmbedderConfig {
    EmbedderConfig { api_key: Some(key.to_string()), ..config(provider) }
}

fn origin(server: &FakeHttp) -> EmbedderOptions {
    EmbedderOptions { fixed_origin: Some(server.url.clone()) }
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|text| text.to_string()).collect()
}

fn error_text(
    result: yukioshi_search::error::Result<Box<dyn yukioshi_search::embed::Embedder + Send + Sync>>,
) -> String {
    match result {
        Ok(_) => panic!("creation should fail"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_missing_api_key_is_reported_when_the_embedder_is_created() {
    let text =
        error_text(create_embedder(&config(ProviderName::Openai), &EmbedderOptions::default()));
    assert_eq!(text, "Missing required setting: indexing.openai.apiKey");
}

#[test]
fn openai_compatible_needs_a_base_url_and_a_model() {
    let mut without_url = config(ProviderName::OpenaiCompatible);
    without_url.model = Some("m".to_string());
    assert!(
        error_text(create_embedder(&without_url, &EmbedderOptions::default())).contains("baseUrl")
    );

    let mut without_model = config(ProviderName::OpenaiCompatible);
    without_model.base_url = Some("https://e.test/v1".to_string());
    assert!(
        error_text(create_embedder(&without_model, &EmbedderOptions::default()))
            .contains("indexing.model")
    );
}

#[test]
fn default_models_come_from_the_spec_table() {
    let model = |c: EmbedderConfig| {
        create_embedder(&c, &EmbedderOptions::default()).expect("create").model().to_string()
    };
    assert_eq!(model(with_key(ProviderName::Openai, "k")), "text-embedding-3-small");
    assert_eq!(model(config(ProviderName::Ollama)), "nomic-embed-text");
    assert_eq!(model(with_key(ProviderName::Voyage, "k")), "voyage-code-3");
    assert_eq!(model(with_key(ProviderName::Mistral, "k")), "codestral-embed-2505");
}

#[test]
fn openai_sends_bearer_auth_and_returns_vectors_in_index_order() {
    let server = FakeHttp::start(
        200,
        &json!({ "data": [{ "index": 1, "embedding": [0, 1] }, { "index": 0, "embedding": [1, 0] }] }).to_string(),
    );
    let embedder = create_embedder(&with_key(ProviderName::Openai, "sk-test"), &origin(&server))
        .expect("create");

    let vectors = embedder.embed(&texts(&["a", "b"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(vectors, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    let request = &server.requests()[0];
    assert_eq!(request.target, "/v1/embeddings");
    assert_eq!(request.body, json!({ "model": "text-embedding-3-small", "input": ["a", "b"] }));
    assert_eq!(request.header("authorization"), Some("Bearer sk-test"));
}

#[test]
fn openai_compatible_appends_embeddings_to_a_base_url() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1, 2] }] }).to_string());
    let mut compatible = config(ProviderName::OpenaiCompatible);
    compatible.base_url = Some(format!("{}/v1/", server.url));
    compatible.model = Some("m".to_string());
    let embedder = create_embedder(&compatible, &EmbedderOptions::default()).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Query).expect("embed");

    assert_eq!(server.requests()[0].target, "/v1/embeddings");
}

#[test]
fn an_azure_deployment_url_keeps_its_query() {
    let url = "https://r.openai.azure.com/openai/deployments/d/embeddings?api-version=2024-02-01";
    assert_eq!(resolve_compatible_url(url).expect("url"), url);
}

#[test]
fn a_databricks_invocations_url_is_kept() {
    let url = "https://host.databricks.test/serving-endpoints/emb/invocations";
    assert_eq!(resolve_compatible_url(url).expect("url"), url);
}

#[test]
fn an_invalid_base_url_is_reported_by_name() {
    let error = resolve_compatible_url("not a url").expect_err("invalid");
    assert_eq!(error.to_string(), "indexing.openai-compatible.baseUrl is not a valid URL");
}

#[test]
fn openai_compatible_without_a_key_sends_no_authorization_header() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let mut compatible = config(ProviderName::OpenaiCompatible);
    compatible.base_url = Some(server.url.clone());
    compatible.model = Some("m".to_string());
    let embedder = create_embedder(&compatible, &EmbedderOptions::default()).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(server.requests()[0].header("authorization"), None);
    assert_eq!(server.requests()[0].header("api-key"), None);
}

#[test]
fn compatible_keys_are_sent_as_bearer_and_api_key() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let mut compatible = config(ProviderName::OpenaiCompatible);
    compatible.base_url = Some(server.url.clone());
    compatible.model = Some("m".to_string());
    compatible.api_key = Some("k-1".to_string());
    let embedder = create_embedder(&compatible, &EmbedderOptions::default()).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(server.requests()[0].header("authorization"), Some("Bearer k-1"));
    assert_eq!(server.requests()[0].header("api-key"), Some("k-1"));
}

#[test]
fn voyage_sends_document_for_indexing_and_query_for_search() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Voyage, "k"), &origin(&server)).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("index");
    embedder.embed(&texts(&["y"]), EmbedPurpose::Query).expect("search");

    let requests = server.requests();
    assert_eq!(requests[0].body["input_type"], "document");
    assert_eq!(requests[1].body["input_type"], "query");
}

#[test]
fn openrouter_pins_the_upstream_provider_when_asked() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let mut pinned = with_key(ProviderName::Openrouter, "k");
    pinned.specific_provider = Some("Azure".to_string());
    let embedder = create_embedder(&pinned, &origin(&server)).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(
        server.requests()[0].body["provider"],
        json!({ "order": ["Azure"], "allow_fallbacks": false })
    );
}

#[test]
fn openrouter_without_a_pin_sends_no_provider_field() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let embedder = create_embedder(&with_key(ProviderName::Openrouter, "k"), &origin(&server))
        .expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert!(server.requests()[0].body.get("provider").is_none());
}

#[test]
fn ollama_posts_to_the_api_embed_route_of_its_base_url() {
    let server = FakeHttp::start(200, &json!({ "embeddings": [[0.5, 0.25]] }).to_string());
    let mut local = config(ProviderName::Ollama);
    local.base_url = Some(format!("{}/", server.url));
    let embedder = create_embedder(&local, &EmbedderOptions::default()).expect("create");

    let vectors = embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(vectors, vec![vec![0.5, 0.25]]);
    let request = &server.requests()[0];
    assert_eq!(request.target, "/api/embed");
    assert_eq!(request.body, json!({ "model": "nomic-embed-text", "input": ["x"] }));
}

#[test]
fn gemini_uses_the_openai_compatible_endpoint() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Gemini, "k"), &origin(&server)).expect("create");

    embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect("embed");

    assert_eq!(server.requests()[0].target, "/v1beta/openai/embeddings");
}

#[test]
fn a_non_2xx_reply_names_the_status_and_never_the_key() {
    let server = FakeHttp::start(401, &json!({ "error": "bad key sk-secret" }).to_string());
    let embedder = create_embedder(&with_key(ProviderName::Mistral, "sk-secret"), &origin(&server))
        .expect("create");

    let error = embedder.embed(&texts(&["x"]), EmbedPurpose::Document).expect_err("401 must fail");

    let message = error.to_string();
    assert!(message.contains("HTTP 401"), "{message}");
    assert!(!message.contains("sk-secret"), "{message}");
}

#[test]
fn a_wrong_vector_count_is_an_error() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": [1] }] }).to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Openai, "k"), &origin(&server)).expect("create");

    let error = embedder.embed(&texts(&["a", "b"]), EmbedPurpose::Document).expect_err("count");

    assert!(error.to_string().contains("1 vectors for 2 texts"), "{error}");
}

#[test]
fn mixed_vector_dimensions_are_an_error() {
    let body = json!({ "data": [{ "embedding": [1, 2] }, { "embedding": [1] }] });
    let server = FakeHttp::start(200, &body.to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Openai, "k"), &origin(&server)).expect("create");

    let error = embedder.embed(&texts(&["a", "b"]), EmbedPurpose::Document).expect_err("mixed");

    assert!(error.to_string().contains("malformed or mixed shape"), "{error}");
}

#[test]
fn non_numeric_values_are_an_error() {
    let server = FakeHttp::start(200, &json!({ "data": [{ "embedding": ["x"] }] }).to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Openai, "k"), &origin(&server)).expect("create");

    let error = embedder.embed(&texts(&["a"]), EmbedPurpose::Document).expect_err("text");

    assert!(error.to_string().contains("malformed"), "{error}");
}

#[test]
fn a_reply_that_is_not_json_is_an_error_without_the_body() {
    let server = FakeHttp::start(200, "<html>not json</html>");
    let embedder =
        create_embedder(&with_key(ProviderName::Openai, "k"), &origin(&server)).expect("create");

    let error = embedder.embed(&texts(&["a"]), EmbedPurpose::Document).expect_err("not json");

    assert_eq!(error.to_string(), "openai returned a body that is not JSON");
}

#[test]
fn empty_input_returns_no_vectors_without_a_request() {
    let server = FakeHttp::start(200, &json!({ "data": [] }).to_string());
    let embedder =
        create_embedder(&with_key(ProviderName::Openai, "k"), &origin(&server)).expect("create");

    let vectors = embedder.embed(&[], EmbedPurpose::Document).expect("empty");

    assert!(vectors.is_empty());
    assert!(server.requests().is_empty());
}

#[test]
fn retries_until_success() {
    let calls = Cell::new(0);
    let result = with_retries(
        || {
            calls.set(calls.get() + 1);
            if calls.get() < 3 { Err(format!("fail {}", calls.get())) } else { Ok("ok") }
        },
        3,
        Duration::from_millis(1),
    );
    assert_eq!(result, Ok("ok"));
    assert_eq!(calls.get(), 3);
}

#[test]
fn rethrows_the_last_error_after_the_final_retry() {
    let calls = Cell::new(0);
    let result: Result<(), String> = with_retries(
        || {
            calls.set(calls.get() + 1);
            Err(format!("fail {}", calls.get()))
        },
        2,
        Duration::from_millis(1),
    );
    assert_eq!(result, Err("fail 3".to_string()));
    assert_eq!(calls.get(), 3);
}
