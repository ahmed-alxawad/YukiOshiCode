//! Response builders for the front's own answers, with the bodies the TypeScript server sends.

use axum::body::Body;
use hyper::header::{CONTENT_TYPE, HeaderValue, WWW_AUTHENTICATE};
use hyper::{Response, StatusCode};
use serde_json::{Value, json};

pub const WWW_AUTHENTICATE_BASIC: &str = "Basic realm=\"Secure Area\"";
pub const UNAUTHORIZED_MESSAGE: &str = "Authentication required";
pub const CROSS_SITE_MESSAGE: &str = "Cross-site requests to the API are not allowed";
pub const ORIGIN_FORBIDDEN: &str = "Forbidden: origin not allowed";
pub const HOST_FORBIDDEN: &str = "Forbidden: unexpected Host header";

/// A JSON answer with the given status.
pub fn json(status: StatusCode, body: &Value) -> Response<Body> {
    let text = body.to_string();
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    response.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

/// A plain-text answer, used for the few refusals that have no JSON body in the TypeScript server.
pub fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    response
}

/// `401` in the TypeScript body. The Basic challenge is sent only where a browser would not show its own prompt.
pub fn unauthorized(challenge: bool) -> Response<Body> {
    let mut response = json(
        StatusCode::UNAUTHORIZED,
        &json!({ "_tag": "UnauthorizedError", "message": UNAUTHORIZED_MESSAGE }),
    );
    if challenge {
        response
            .headers_mut()
            .insert(WWW_AUTHENTICATE, HeaderValue::from_static(WWW_AUTHENTICATE_BASIC));
    }
    response
}

/// `403` for a cross-site API request, in the TypeScript `ForbiddenError` body.
pub fn cross_site() -> Response<Body> {
    json(StatusCode::FORBIDDEN, &json!({ "_tag": "ForbiddenError", "message": CROSS_SITE_MESSAGE }))
}

/// `503` while the upstream cannot be reached, with the TypeScript starting body and a one-second retry.
pub fn unavailable() -> Response<Body> {
    let mut response =
        json(StatusCode::SERVICE_UNAVAILABLE, &json!({ "code": "service_starting" }));
    response.headers_mut().insert("retry-after", HeaderValue::from_static("1"));
    response
}
