//! The JSON request that every HTTP embedder makes, and the checks on the vectors that come back.
//!
//! Errors never include the URL, the body or the headers, so an API key cannot reach a log.

use std::time::Duration;

use reqwest::blocking::Client;
use serde_json::Value;

use crate::error::{Error, Result};

/// One POST with a JSON body. Any status outside 2xx is an error that names only the status.
pub fn post_json(
    client: &Client,
    label: &str,
    url: &str,
    headers: &[(String, String)],
    body: &Value,
    timeout: Duration,
) -> Result<Value> {
    let mut request = client
        .post(url)
        .timeout(timeout)
        .header("content-type", "application/json")
        .body(body.to_string());
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.send().map_err(|source| Error::EmbedSend {
        label: label.to_string(),
        source: source.without_url(),
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Error::EmbedStatus { label: label.to_string(), status });
    }
    let text = response.text().map_err(|source| Error::EmbedSend {
        label: label.to_string(),
        source: source.without_url(),
    })?;
    serde_json::from_str(&text)
        .map_err(|source| Error::EmbedBody { label: label.to_string(), source })
}

/// The bearer header, sent only when there is a key.
pub fn bearer_headers(api_key: Option<&str>) -> Vec<(String, String)> {
    match api_key.filter(|key| !key.is_empty()) {
        Some(key) => vec![("authorization".to_string(), format!("Bearer {key}"))],
        None => Vec::new(),
    }
}

/// Checks the count and shape of the vectors; a short or ragged reply would corrupt the index.
pub fn check_vectors(
    label: &str,
    vectors: Option<&Value>,
    expected: usize,
) -> Result<Vec<Vec<f64>>> {
    let Some(Value::Array(items)) = vectors else {
        return Err(Error::EmbedNoVectors { label: label.to_string() });
    };
    let parsed: Vec<Option<Vec<f64>>> = items.iter().map(as_vector).collect();
    check_parsed(label, parsed, expected)
}

/// OpenAI-style replies carry `data[].embedding`; an `index` field sets the order, and missing indexes count as 0.
pub fn open_ai_vectors(label: &str, body: &Value, expected: usize) -> Result<Vec<Vec<f64>>> {
    let Some(Value::Array(data)) = body.get("data") else {
        return Err(Error::EmbedNoData { label: label.to_string() });
    };
    let mut items: Vec<(f64, Option<&Value>)> =
        data.iter().map(|item| (order_of(item), item.get("embedding"))).collect();
    // A stable sort keeps replies with equal indexes in the order they came, as the TypeScript sort does.
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let vectors: Vec<Option<&Value>> = items.into_iter().map(|(_, embedding)| embedding).collect();
    let parsed: Vec<Option<Vec<f64>>> =
        vectors.into_iter().map(|v| v.and_then(as_vector)).collect();
    check_parsed(label, parsed, expected)
}

fn check_parsed(
    label: &str,
    parsed: Vec<Option<Vec<f64>>>,
    expected: usize,
) -> Result<Vec<Vec<f64>>> {
    if parsed.len() != expected {
        return Err(Error::EmbedCount { label: label.to_string(), got: parsed.len(), expected });
    }
    let dimension = parsed.first().and_then(Option::as_ref).map(Vec::len);
    parsed
        .into_iter()
        .map(|vector| match vector {
            Some(values) if Some(values.len()) == dimension => Ok(values),
            _ => Err(Error::EmbedShape { label: label.to_string() }),
        })
        .collect()
}

fn order_of(item: &Value) -> f64 {
    item.get("index").and_then(Value::as_f64).unwrap_or(0.0)
}

/// A non-empty array of finite numbers, or nothing.
fn as_vector(value: &Value) -> Option<Vec<f64>> {
    let Value::Array(items) = value else { return None };
    if items.is_empty() {
        return None;
    }
    items.iter().map(|item| item.as_f64().filter(|x| x.is_finite())).collect()
}
