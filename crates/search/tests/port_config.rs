//! Port of packages/code-search/test/config.test.ts.

use serde_json::json;
use yukioshi_search::config::{IndexingConfig, OpenResult, open_options};
use yukioshi_search::types::ProviderName;

fn parse(value: serde_json::Value) -> Result<IndexingConfig, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn accepts_an_empty_section_and_rejects_unknown_keys() {
    assert!(parse(json!({})).is_ok());
    assert!(parse(json!({ "enabled": true, "unknownKey": 1 })).is_err());
    assert!(parse(json!({ "openai": { "apiKey": "k", "extra": "x" } })).is_err());
}

#[test]
fn keeps_the_documented_numeric_ranges() {
    assert!(parse(json!({ "searchMinScore": 1.5 })).is_err());
    assert!(parse(json!({ "searchMinScore": 0 })).is_ok());
    assert!(parse(json!({ "searchMaxResults": 0 })).is_err());
    assert!(parse(json!({ "embeddingBatchSize": 2.5 })).is_err());
    assert!(parse(json!({ "dimension": null })).is_ok());
}

#[test]
fn normalises_file_extensions_to_lowercase_dotted_sorted_and_unique() {
    let parsed = parse(json!({ "fileExtensions": ["TS", ".py", "ts", " .Go "] })).expect("parse");
    assert_eq!(parsed.file_extensions, Some(vec![".go".into(), ".py".into(), ".ts".into()]));
    assert!(parse(json!({ "fileExtensions": [] })).is_err());
    assert!(parse(json!({ "fileExtensions": ["."] })).is_err());
}

#[test]
fn needs_an_openai_key_by_default_and_never_echoes_it() {
    let missing = open_options(&parse(json!({})).expect("parse"));
    assert!(matches!(missing, OpenResult::NotConfigured { .. }));

    match open_options(&parse(json!({ "openai": { "apiKey": "sk-secret-value" } })).expect("parse"))
    {
        OpenResult::Configured(options) => {
            assert_eq!(options.provider, ProviderName::Openai);
            assert_eq!(options.api_key.as_ref().map(|k| k.expose()), Some("sk-secret-value"));
            assert!(!format!("{options:?}").contains("sk-secret-value"));
        }
        other => panic!("expected a configured embedder, got {other:?}"),
    }
}

#[test]
fn reads_only_the_chosen_providers_section() {
    let config = parse(json!({ "provider": "gemini", "openai": { "apiKey": "sk-openai-secret" } }))
        .expect("parse");
    match open_options(&config) {
        OpenResult::NotConfigured { reason } => assert!(!reason.contains("sk-openai-secret")),
        other => panic!("expected not configured, got {other:?}"),
    }
}

#[test]
fn maps_the_section_fields_and_the_search_options() {
    let config = parse(json!({
        "provider": "bedrock",
        "model": null,
        "vectorStore": "qdrant",
        "searchMinScore": 0.5,
        "searchMaxResults": 20,
        "embeddingBatchSize": 30,
        "scannerMaxBatchRetries": 5,
        "fileExtensions": ["py"],
        "bedrock": { "region": "eu-west-1", "profile": "work" },
        "qdrant": { "url": "http://qdrant.internal:6333" }
    }))
    .expect("parse");
    let OpenResult::Configured(options) = open_options(&config) else {
        panic!("expected a configured embedder");
    };
    assert_eq!(options.provider, ProviderName::Bedrock);
    assert_eq!(options.model, None);
    assert_eq!(options.region.as_deref(), Some("eu-west-1"));
    assert_eq!(options.profile.as_deref(), Some("work"));
    assert_eq!(options.min_score, Some(0.5));
    assert_eq!(options.max_results, Some(20));
    assert_eq!(options.batch_size, Some(30));
    assert_eq!(options.retries, Some(5));
    assert_eq!(options.extensions, Some(vec![".py".into()]));
    assert_eq!(options.dimension, None);
    assert_eq!(options.qdrant.and_then(|q| q.url).as_deref(), Some("http://qdrant.internal:6333"));
}

#[test]
fn ollama_works_without_a_key_and_openai_compatible_needs_a_base_url_and_a_model() {
    let ollama = parse(json!({ "provider": "ollama" })).expect("parse");
    assert!(matches!(open_options(&ollama), OpenResult::Configured(_)));

    let no_url = parse(json!({ "provider": "openai-compatible", "model": "m" })).expect("parse");
    assert!(matches!(open_options(&no_url), OpenResult::NotConfigured { .. }));

    let no_model = parse(json!({ "provider": "openai-compatible", "openai-compatible": { "baseUrl": "https://x/v1" } }))
        .expect("parse");
    assert!(matches!(open_options(&no_model), OpenResult::NotConfigured { .. }));

    let ready = parse(json!({
        "provider": "openai-compatible",
        "model": "embed-1",
        "openai-compatible": { "baseUrl": "https://x/v1/embeddings" }
    }))
    .expect("parse");
    let OpenResult::Configured(options) = open_options(&ready) else {
        panic!("expected a configured embedder");
    };
    assert_eq!(options.base_url.as_deref(), Some("https://x/v1/embeddings"));
}
