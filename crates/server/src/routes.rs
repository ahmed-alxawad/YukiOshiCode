//! The routes the front answers itself. Every other route is proxied to the upstream.

use hyper::Method;

/// A route answered by the front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// `GET /api/info`: identity, URLs and readiness.
    Info,
    /// `GET /api/health`: the body of the existing `GET /global/health` route.
    Health,
    /// `GET /api/version`: the version of the front.
    Version,
}

/// The own route for a method and a raw path, if the front answers it.
pub fn match_own(method: &Method, path: &str) -> Option<Own> {
    if method != Method::GET {
        return None;
    }
    match path {
        "/api/info" => Some(Own::Info),
        "/api/health" => Some(Own::Health),
        "/api/version" => Some(Own::Version),
        _ => None,
    }
}
