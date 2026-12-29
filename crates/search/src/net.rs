//! The blocking HTTP client shared by the vector stores and the embedding providers.

use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::Proxy;
use reqwest::Url;
use reqwest::blocking::Client;

/// Where a request for another host is sent instead: a port nothing listens on, so the request fails at once.
const REFUSED_PROXY: &str = "http://127.0.0.1:9";

static LOOPBACK_ONLY: AtomicBool = AtomicBool::new(false);

/// Test helpers call this before they build any client. Every client built afterwards can reach only 127.0.0.1:
/// requests for other hosts, names and address literals alike, are routed to a refused port before any DNS lookup.
pub fn refuse_remote_hosts() {
    LOOPBACK_ONLY.store(true, Ordering::SeqCst);
}

/// Builds a client with rustls and the ring provider. The provider is installed once; an already installed
/// provider is kept, since either one works.
pub fn new_client(timeout: Duration) -> reqwest::Result<Client> {
    install_crypto_provider();
    let builder = Client::builder().timeout(timeout);
    if LOOPBACK_ONLY.load(Ordering::SeqCst) {
        return builder.no_proxy().proxy(Proxy::custom(route_remote_away)).build();
    }
    builder.build()
}

/// Loopback requests go direct; anything else is handed to the refused port.
fn route_remote_away(url: &Url) -> Option<&'static str> {
    if url.host_str() == Some("127.0.0.1") { None } else { Some(REFUSED_PROXY) }
}

// The deprecation is about post-quantum key exchange, which this client does not ask for.
#[allow(deprecated)]
fn install_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
