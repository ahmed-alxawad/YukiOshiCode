//! The test guard: once a test helper has turned on the loopback rule, a client may not reach any other address.

use std::time::Duration;

#[test]
fn a_client_cannot_reach_another_address_once_the_rule_is_on() {
    yukioshi_search::net::refuse_remote_hosts();
    let client = yukioshi_search::net::new_client(Duration::from_secs(5)).expect("client");

    for url in [
        "http://93.184.216.34/",
        "http://example.com/",
        "https://10.0.0.1/",
        "http://[2001:db8::1]/",
    ] {
        assert!(client.get(url).send().is_err(), "{url} must not be reached");
    }
}
