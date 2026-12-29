//! The blocking HTTP client shared by the vector stores and the embedding providers.

use std::sync::Once;
use std::time::Duration;

use reqwest::blocking::Client;

/// Builds a client with rustls and the ring provider. The provider is installed once; an already installed
/// provider is kept, since either one works.
pub fn new_client(timeout: Duration) -> reqwest::Result<Client> {
    install_crypto_provider();
    Client::builder().timeout(timeout).build()
}

// The deprecation is about post-quantum key exchange, which this client does not ask for.
#[allow(deprecated)]
fn install_crypto_provider() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}
