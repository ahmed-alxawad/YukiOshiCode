//! The Qdrant store: one collection on a Qdrant server, reached over plain HTTP.
//!
//! Requests, paths, filters and error texts follow the TypeScript store, so both programs can
//! read the same collection.

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{SearchHit, SearchOptions, StoredChunk, VectorStore};
use crate::error::{Error, Result};
use crate::net::new_client;
use crate::types::Chunk;

const SCROLL_PAGE_SIZE: usize = 256;
/// An unresponsive server must not stall the indexing queue forever.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct QdrantOptions {
    pub url: String,
    pub api_key: Option<String>,
    pub collection: String,
    pub dimension: usize,
}

/// The payload stored with every point. The marker is set only on the placeholder of a file without chunks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Payload {
    path: String,
    #[serde(rename = "startLine")]
    start_line: usize,
    #[serde(rename = "endLine")]
    end_line: usize,
    text: String,
    hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marker: Option<bool>,
}

#[derive(Debug, Serialize)]
struct Point {
    id: String,
    vector: Vec<f64>,
    payload: Payload,
}

/// Points of files with no chunks carry this unit vector; the search filter leaves them out.
fn marker_vector(dimension: usize) -> Vec<f64> {
    (0..dimension).map(|index| if index == 0 { 1.0 } else { 0.0 }).collect()
}

/// Opens the store and makes sure the collection exists with the right dimension.
pub fn open_qdrant_store(options: &QdrantOptions) -> Result<QdrantStore> {
    let client = QdrantClient::new(options)?;
    client.ensure_collection(options.dimension)?;
    Ok(QdrantStore { client, dimension: options.dimension })
}

pub struct QdrantStore {
    client: QdrantClient,
    dimension: usize,
}

impl VectorStore for QdrantStore {
    fn file_hashes(&self) -> Result<BTreeMap<String, String>> {
        let mut hashes = BTreeMap::new();
        for payload in self.client.scroll_payloads()? {
            hashes.insert(payload.path, payload.hash);
        }
        Ok(hashes)
    }

    fn replace_file(&self, path: &str, hash: &str, chunks: &[StoredChunk]) -> Result<()> {
        self.client.delete_by_path(path)?;
        let points: Vec<Point> = if chunks.is_empty() {
            vec![marker_point(path, hash, self.dimension)]
        } else {
            chunks.iter().map(|stored| to_point(stored, hash)).collect()
        };
        self.client.upsert(&points)
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        self.client.delete_by_path(path)
    }

    fn search(&self, vector: &[f64], options: SearchOptions) -> Result<Vec<SearchHit>> {
        self.client.search(vector, options)
    }

    fn clear(&self) -> Result<()> {
        self.client.delete_collection()?;
        self.client.create_collection(self.dimension)
    }
}

fn to_point(stored: &StoredChunk, hash: &str) -> Point {
    Point {
        id: new_point_id(),
        vector: stored.vector.clone(),
        payload: Payload {
            path: stored.chunk.path.clone(),
            start_line: stored.chunk.start_line,
            end_line: stored.chunk.end_line,
            text: stored.chunk.text.clone(),
            hash: hash.to_string(),
            marker: None,
        },
    }
}

fn marker_point(path: &str, hash: &str, dimension: usize) -> Point {
    Point {
        id: new_point_id(),
        vector: marker_vector(dimension),
        payload: Payload {
            path: path.to_string(),
            start_line: 0,
            end_line: 0,
            text: String::new(),
            hash: hash.to_string(),
            marker: Some(true),
        },
    }
}

fn new_point_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

struct QdrantClient {
    http: Client,
    base_url: String,
    /// The original URL, as the person wrote it, for error messages.
    url: String,
    api_key: Option<String>,
    collection_path: String,
}

/// A reply from the server: the status and the parsed body, if there was one.
struct Reply {
    status: u16,
    body: Option<Value>,
}

impl QdrantClient {
    fn new(options: &QdrantOptions) -> Result<Self> {
        let http = new_client(REQUEST_TIMEOUT)
            .map_err(|source| Error::QdrantConnect { url: options.url.clone(), source })?;
        Ok(Self {
            http,
            base_url: options.url.trim_end_matches('/').to_string(),
            url: options.url.clone(),
            api_key: options.api_key.clone().filter(|key| !key.is_empty()),
            collection_path: format!("/collections/{}", encode_uri_component(&options.collection)),
        })
    }

    fn ensure_collection(&self, dimension: usize) -> Result<()> {
        let existing = self.request("GET", &self.collection_path, None, &[404])?;
        if existing.status == 404 {
            return self.create_collection(dimension);
        }
        let size = existing
            .body
            .as_ref()
            .and_then(|body| body.pointer("/result/config/params/vectors/size"))
            .and_then(Value::as_u64);
        if size != Some(dimension as u64) {
            self.delete_collection()?;
            self.create_collection(dimension)?;
        }
        Ok(())
    }

    fn create_collection(&self, dimension: usize) -> Result<()> {
        let body = json!({ "vectors": { "size": dimension, "distance": "Cosine" } });
        self.request("PUT", &self.collection_path, Some(&body), &[]).map(|_| ())
    }

    fn delete_collection(&self) -> Result<()> {
        self.request("DELETE", &self.collection_path, None, &[]).map(|_| ())
    }

    fn upsert(&self, points: &[Point]) -> Result<()> {
        let path = format!("{}/points?wait=true", self.collection_path);
        self.request("PUT", &path, Some(&json!({ "points": points })), &[]).map(|_| ())
    }

    fn delete_by_path(&self, path: &str) -> Result<()> {
        let body = json!({ "filter": { "must": [{ "key": "path", "match": { "value": path } }] } });
        let route = format!("{}/points/delete?wait=true", self.collection_path);
        self.request("POST", &route, Some(&body), &[]).map(|_| ())
    }

    fn search(&self, vector: &[f64], options: SearchOptions) -> Result<Vec<SearchHit>> {
        let body = json!({
            "vector": vector,
            "limit": options.limit,
            "score_threshold": options.min_score,
            "with_payload": true,
            "filter": { "must_not": [{ "key": "marker", "match": { "value": true } }] },
        });
        let route = format!("{}/points/search", self.collection_path);
        let reply = self.request("POST", &route, Some(&body), &[])?;
        let results = reply.body.as_ref().and_then(|body| body.get("result"));
        let Some(Value::Array(points)) = results else {
            return Ok(Vec::new());
        };
        points.iter().map(to_hit).collect()
    }

    /// Walks every page of the collection and returns the payload of each point.
    fn scroll_payloads(&self) -> Result<Vec<Payload>> {
        let mut payloads = Vec::new();
        let mut offset = Value::Null;
        let route = format!("{}/points/scroll", self.collection_path);
        loop {
            let body = json!({
                "limit": SCROLL_PAGE_SIZE,
                "with_payload": true,
                "with_vector": false,
                "offset": offset,
            });
            let reply = self.request("POST", &route, Some(&body), &[])?;
            let page = reply.body.as_ref().and_then(|body| body.get("result"));
            if let Some(points) = page.and_then(|page| page.get("points")).and_then(Value::as_array)
            {
                for point in points {
                    if let Some(payload) = point.get("payload") {
                        payloads.push(
                            serde_json::from_value(payload.clone()).map_err(Error::QdrantReply)?,
                        );
                    }
                }
            }
            match page.and_then(|page| page.get("next_page_offset")) {
                None | Some(Value::Null) => return Ok(payloads),
                Some(next) => offset = next.clone(),
            }
        }
    }

    fn request(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
        allowed_statuses: &[u16],
    ) -> Result<Reply> {
        let response = self.dispatch(method, path, body)?;
        let status = response.status().as_u16();
        let text = response.text().map_err(|source| self.connect_error(source))?;
        if !(200..300).contains(&status) && !allowed_statuses.contains(&status) {
            return Err(Error::QdrantStatus {
                method,
                path: path.to_string(),
                status,
                detail: text,
            });
        }
        let body = if text.is_empty() {
            None
        } else {
            Some(serde_json::from_str(&text).map_err(Error::QdrantReply)?)
        };
        Ok(Reply { status, body })
    }

    fn dispatch(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::blocking::Response> {
        let url = format!("{}{}", self.base_url, path);
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut request = self.http.request(method, url).header("content-type", "application/json");
        if let Some(key) = &self.api_key {
            request = request.header("api-key", key);
        }
        if let Some(body) = body {
            request = request.body(body.to_string());
        }
        request.send().map_err(|source| self.connect_error(source))
    }

    fn connect_error(&self, source: reqwest::Error) -> Error {
        Error::QdrantConnect { url: self.url.clone(), source }
    }
}

fn to_hit(point: &Value) -> Result<SearchHit> {
    let score = point.get("score").and_then(Value::as_f64).unwrap_or(0.0);
    let payload: Payload =
        serde_json::from_value(point.get("payload").cloned().unwrap_or(Value::Null))
            .map_err(Error::QdrantReply)?;
    Ok(SearchHit {
        chunk: Chunk {
            path: payload.path,
            start_line: payload.start_line,
            end_line: payload.end_line,
            text: payload.text,
        },
        score,
    })
}

/// Percent-encodes like JavaScript's `encodeURIComponent`: letters, digits and `-_.!~*'()` stay as they are.
pub fn encode_uri_component(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}
