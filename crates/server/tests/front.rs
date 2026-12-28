//! HTTP-level tests of the front against a fake upstream on 127.0.0.1. Ports are the front's own; no real settings
//! or service files are touched.
mod common;

use std::time::Duration;

use common::{
    PASSWORD, Reply, addr, basic, config_for, fake_upstream, get, good_basic, read_some, send_raw,
    start_front,
};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use yukioshi_server::auth::Auth;
use yukioshi_server::config::{Secret, Upstream};
use yukioshi_server::{State, start};

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| u64::try_from(value.as_millis()).unwrap_or(0))
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn auth_token() -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("yukioshi:{PASSWORD}"));
    percent(&encoded)
}

fn json_body(reply: &Reply) -> serde_json::Value {
    serde_json::from_slice(&reply.body).unwrap_or(serde_json::Value::Null)
}

// ---- authentication ---------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_credentials_get_the_typescript_401() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let reply = send_raw(
        port,
        &format!("GET /api/info HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(reply.status, 401);
    assert_eq!(json_body(&reply)["_tag"], "UnauthorizedError");
    assert_eq!(json_body(&reply)["message"], "Authentication required");
    assert_eq!(reply.header("www-authenticate"), Some("Basic realm=\"Secure Area\""));

    let fetch = send_raw(
        port,
        &format!("GET /api/info HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Mode: cors\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(fetch.status, 401);
    assert_eq!(fetch.header("www-authenticate"), None, "a fetch gets no browser challenge");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passwords_and_usernames_are_checked() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let good = send_raw(port, &get("/api/info", port, "")).await;
    assert_eq!(good.status, 200);
    let wrong_password = format!(
        "GET /api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        basic("yukioshi", "wrong")
    );
    assert_eq!(send_raw(port, &wrong_password).await.status, 401);
    let wrong_user = format!(
        "GET /api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        basic("custom", PASSWORD)
    );
    assert_eq!(send_raw(port, &wrong_user).await.status, 401);
    let scheme_case = format!(
        "GET /api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: basic {}\r\nConnection: close\r\n\r\n",
        good_basic().trim_start_matches("Basic ")
    );
    assert_eq!(send_raw(port, &scheme_case).await.status, 200, "the scheme is case-insensitive");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auth_token_query_signs_in_like_basic() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let reply = send_raw(
        port,
        &format!(
            "GET /api/info?auth_token={} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            auth_token()
        ),
    )
    .await;
    assert_eq!(reply.status, 200);
    let bad = send_raw(port, "GET /api/info?auth_token=eHk6eHk%3D HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
    assert_eq!(bad.status, 401);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_tokens_sign_in_and_tampering_fails() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let auth = Auth::new(Secret::new(PASSWORD), "yukioshi");
    let token = auth.issue_session(now_ms()).expect("session token");
    let good = format!(
        "GET /api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        basic("yukioshi", &token)
    );
    assert_eq!(send_raw(port, &good).await.status, 200);
    let tampered = format!("{token}x");
    let bad = format!(
        "GET /api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        basic("yukioshi", &tampered)
    );
    assert_eq!(send_raw(port, &bad).await.status, 401);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_tickets_read_one_path_without_the_password() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let auth = Auth::new(Secret::new(PASSWORD), "yukioshi");
    let (ticket, _) = auth.issue_file_ticket("gpu:~/a.png", now_ms()).expect("ticket");
    let path = percent("gpu:~/a.png");
    let ok = send_raw(
        port,
        &format!("GET /api/experimental/machine/file/read?path={path}&ticket={ticket} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(ok.status, 200, "a valid ticket for its own path is forwarded");
    let other = percent("gpu:~/b.png");
    let refused = send_raw(
        port,
        &format!("GET /api/experimental/machine/file/read?path={other}&ticket={ticket} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(refused.status, 401, "the ticket does not open another path");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ticketed_connects_and_trigger_and_pairing_skip_the_password() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let pty = send_raw(port, "GET /api/pty/p1/connect?ticket=abc HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
    assert_eq!(pty.status, 200);
    let two = send_raw(port, "GET /api/pty/p1/connect?ticket=a&ticket=b HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
    assert_eq!(two.status, 401, "two tickets are not one ticket");
    let no_ticket = send_raw(
        port,
        "GET /api/pty/p1/connect HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(no_ticket.status, 401);
    let trigger = send_raw(port, "POST /trigger HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    assert_eq!(trigger.status, 200, "the trigger route checks its own token upstream");
    let pair = send_raw(
        port,
        "GET /auth/connect/abc HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(pair.status, 200, "pairing links are redeemed upstream");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_exempt_until_the_service_is_ready() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    front.status().set(State::Starting);
    let pty = send_raw(port, "GET /api/pty/p1/connect?ticket=abc HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
    assert_eq!(pty.status, 401, "a starting service asks for the password");
    let info = send_raw(port, &get("/api/info", port, "")).await;
    assert_eq!(info.status, 503);
    assert_eq!(info.header("retry-after"), Some("1"));
    assert!(json_body(&info).get("hostname").is_none(), "the starting body has no hostname");
    front.status().set(State::Failed);
    assert_eq!(send_raw(port, &get("/api/info", port, "")).await.status, 500);
    front.status().set(State::Ready);
    front.shutdown().await;
}

// ---- host, origin and Fetch Metadata ----------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unexpected_hosts_are_refused_even_with_a_password() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let refused = send_raw(
        port,
        &get("/api/info", port, "").replace(&format!("127.0.0.1:{port}"), "attacker.example"),
    )
    .await;
    assert_eq!(refused.status, 403);
    assert_eq!(json_body(&refused)["error"], "Forbidden: unexpected Host header");
    let local = send_raw(
        port,
        &get("/api/info", port, "").replace(&format!("127.0.0.1:{port}"), "localhost:3000"),
    )
    .await;
    assert_eq!(local.status, 200);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn strict_host_can_be_turned_off_for_tests_only() {
    let upstream = fake_upstream().await;
    let mut config = config_for(upstream.upstream()).await;
    config.strict_host = false;
    let front = start(config).await.expect("front starts");
    let port = front.port();
    let reply = send_raw(
        port,
        &get("/api/info", port, "").replace(&format!("127.0.0.1:{port}"), "attacker.example"),
    )
    .await;
    assert_eq!(reply.status, 200);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsafe_methods_need_an_allowed_origin() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let post = |origin: &str| {
        format!(
            "POST /api/thing HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {}\r\nOrigin: {origin}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            good_basic()
        )
    };
    let hostile = send_raw(port, &post("https://attacker.example")).await;
    assert_eq!(hostile.status, 403);
    assert_eq!(json_body(&hostile)["error"], "Forbidden: origin not allowed");
    assert_eq!(send_raw(port, &post("http://localhost:3000")).await.status, 200);
    assert_eq!(
        send_raw(port, &post(&format!("http://127.0.0.1:{port}"))).await.status,
        200,
        "same host passes"
    );
    let no_origin = format!(
        "POST /api/thing HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &no_origin).await.status, 200);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preflight_names_only_allowed_origins() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let allowed = send_raw(
        port,
        "OPTIONS /api/info HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost:3000\r\nAccess-Control-Request-Method: GET\r\nAccess-Control-Request-Headers: authorization\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(allowed.status, 204);
    assert_eq!(allowed.header("access-control-allow-origin"), Some("http://localhost:3000"));
    assert_eq!(allowed.header("access-control-allow-headers"), Some("authorization"));
    assert_eq!(allowed.header("access-control-max-age"), Some("86400"));
    assert_eq!(
        allowed.header("access-control-allow-methods"),
        Some("GET, HEAD, PUT, PATCH, POST, DELETE")
    );
    assert_eq!(allowed.header("access-control-expose-headers"), Some("etag,vary"));
    let denied = send_raw(
        port,
        "OPTIONS /api/info HTTP/1.1\r\nHost: localhost\r\nOrigin: https://untrusted.example.com\r\nAccess-Control-Request-Method: GET\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(denied.status, 204);
    assert_eq!(denied.header("access-control-allow-origin"), None);
    assert_eq!(
        denied.header("access-control-allow-headers"),
        Some(""),
        "no requested headers means an empty list"
    );
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_site_api_requests_are_refused_and_pairing_is_not() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let nav = "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\n";
    let page = send_raw(port, &get("/api/info", port, nav)).await;
    assert_eq!(page.status, 403);
    assert_eq!(json_body(&page)["_tag"], "ForbiddenError");
    let other = send_raw(
        port,
        &get(
            "/api/info",
            port,
            "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: cors\r\nOrigin: https://example.com\r\n",
        ),
    )
    .await;
    assert_eq!(other.status, 403);
    let app = send_raw(port, &get("/api/info", port, "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: cors\r\nOrigin: https://app.yukioshi.com\r\n")).await;
    assert_eq!(app.status, 200);
    let pairing = send_raw(port, &format!("GET /auth/connect/expired HTTP/1.1\r\nHost: localhost\r\n{nav}Accept: text/html\r\nConnection: close\r\n\r\n")).await;
    assert_eq!(pairing.status, 200, "pairing links are opened from other sites on purpose");
    let view = send_raw(port, &get("/api/experimental/artifacts/art_1/view/", port, nav)).await;
    assert_eq!(view.status, 200, "artifact views are opened from other sites");
    front.shutdown().await;
}

// ---- raw URL rules ----------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tricky_targets_are_refused_before_routing() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let no_auth = |target: &str| {
        format!("GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
    };
    assert_eq!(send_raw(port, &no_auth("//a:b/api/info")).await.status, 401);
    let with_auth = format!(
        "GET //a:b/api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &with_auth).await.status, 404);
    assert_eq!(
        send_raw(
            port,
            &no_auth("/x/%2e%2e/api/experimental/machine/file/read?path=gpu%3Aa&ticket=1")
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send_raw(port, &no_auth("/api/experimental/machine/file/read;path=x&a=/../read?ticket=1"))
            .await
            .status,
        401
    );
    let dots = format!(
        "GET /api/%2e%2e/x HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &dots).await.status, 404);
    let smuggled = format!(
        "GET //api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &smuggled).await.status, 403);
    let upper = format!(
        "GET /API/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &upper).await.status, 403);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absolute_form_targets_never_reach_another_host() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let request = format!(
        "GET http://evil.example/api/info HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &request).await.status, 404);
    assert!(upstream.requests().is_empty(), "nothing was forwarded");
    front.shutdown().await;
}

// ---- own routes ------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn own_routes_answer_with_the_expected_bodies() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let info = send_raw(port, &get("/api/info", port, "")).await;
    assert_eq!(info.status, 200);
    let body = json_body(&info);
    assert_eq!(body["urls"][0], format!("http://127.0.0.1:{port}"));
    assert!(body["pid"].is_u64());
    assert!(body["paths"]["tmp"].is_string());
    let health = send_raw(port, &get("/api/health", port, "")).await;
    assert_eq!(json_body(&health)["healthy"], true);
    assert_eq!(json_body(&health)["version"], env!("CARGO_PKG_VERSION"));
    let version = send_raw(port, &get("/api/version", port, "")).await;
    assert_eq!(json_body(&version)["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        send_raw(port, "GET /api/version HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .status,
        401
    );
    assert_eq!(upstream.requests().len(), 0, "own routes never reach the upstream");
    front.shutdown().await;
}

// ---- proxy ------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proxied_requests_keep_their_path_and_are_not_redirected() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let reply = send_raw(port, &get("/some/path?x=1&y=two", port, "")).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.text(), "upstream ok /some/path?x=1&y=two\n");
    let redirect = send_raw(port, &get("/redirect", port, "")).await;
    assert_eq!(redirect.status, 302);
    assert_eq!(
        redirect.header("location"),
        Some("http://evil.example/"),
        "the redirect is passed on, not followed"
    );
    let seen = upstream.requests();
    assert!(seen.iter().any(|line| line.starts_with("GET /some/path?x=1&y=two host=127.0.0.1:")));
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hop_by_hop_headers_do_not_cross_the_proxy() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let extra = "Proxy-Connection: keep-alive\r\nKeep-Alive: timeout=5\r\nTE: trailers\r\nX-Custom-Hop: 1\r\nConnection: X-Custom-Hop\r\n";
    let reply = send_raw(port, &get("/hop", port, extra)).await;
    assert_eq!(reply.status, 200);
    let record = upstream.requests().join("\n");
    for name in ["proxy-connection", "keep-alive", "te", "x-custom-hop"] {
        assert!(!record.contains(name), "{name} crossed the proxy: {record}");
    }
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_and_odd_upgrades_are_refused() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let connect = format!(
        "CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example:443\r\nAuthorization: {}\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &connect).await.status, 405);
    let h2c = format!(
        "GET /x HTTP/1.1\r\nHost: localhost\r\nAuthorization: {}\r\nConnection: Upgrade\r\nUpgrade: h2c\r\nConnection: close\r\n\r\n",
        good_basic()
    );
    assert_eq!(send_raw(port, &h2c).await.status, 400);
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_upstream_answers_starting() {
    let port = common::free_port().await;
    let upstream = Upstream::parse(&format!("http://127.0.0.1:{port}")).expect("upstream");
    let front = start_front(upstream).await;
    let front_port = front.port();
    let reply = send_raw(front_port, &get("/anything", front_port, "")).await;
    assert_eq!(reply.status, 503);
    assert_eq!(json_body(&reply)["code"], "service_starting");
    assert_eq!(reply.header("retry-after"), Some("1"));
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_upgrades_pass_through_for_tunnels() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let handshake = "GET /api/experimental/browser/tunnel HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nx-yukioshi-browser-ticket: ticket-1\r\n\r\n";
    let echoed = round_trip_upgrade(port, handshake, b"ping-tunnel").await;
    assert_eq!(echoed, b"ping-tunnel");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn machine_links_need_machines_turned_on() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let handshake = "GET /api/experimental/machine/link HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    let refused =
        send_raw(port, &handshake.replace("\r\n\r\n", "\r\nConnection: close\r\n\r\n")).await;
    assert_eq!(refused.status, 401, "with machines off the link asks for the password");
    front.shutdown().await;

    let upstream = fake_upstream().await;
    let mut config = config_for(upstream.upstream()).await;
    config.machines = true;
    let front = start(config).await.expect("front starts");
    let port = front.port();
    let echoed = round_trip_upgrade(port, handshake, b"ping-link").await;
    assert_eq!(echoed, b"ping-link");
    front.shutdown().await;
}

/// Sends an upgrade request, checks for `101` and returns what the echo sends back for `payload`.
async fn round_trip_upgrade(port: u16, handshake: &str, payload: &[u8]) -> Vec<u8> {
    let mut stream = TcpStream::connect(addr(port)).await.expect("connect");
    stream.write_all(handshake.as_bytes()).await.expect("write handshake");
    let mut buffer = Vec::new();
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        if read_some(&mut stream, &mut buffer).await == 0 {
            break;
        }
    }
    assert!(
        String::from_utf8_lossy(&buffer).starts_with("HTTP/1.1 101"),
        "expected 101: {}",
        String::from_utf8_lossy(&buffer)
    );
    let head_end = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map_or(buffer.len(), |index| index + 4);
    let mut rest = buffer.split_off(head_end);
    stream.write_all(payload).await.expect("write payload");
    while rest.len() < payload.len() {
        if read_some(&mut stream, &mut rest).await == 0 {
            break;
        }
    }
    rest.truncate(payload.len());
    rest
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_bodies_stream_through_intact() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let reply = send_raw(port, &get("/big", port, "")).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body.len(), 10 * 1024 * 1024);
    assert!(reply.body.iter().all(|byte| *byte == b'a'));
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_event_arrives_before_the_stream_ends_and_a_leaving_client_closes_upstream() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    let mut stream = TcpStream::connect(addr(port)).await.expect("connect");
    stream
        .write_all(get("/sse", port, "Accept: text/event-stream\r\n").as_bytes())
        .await
        .expect("write");
    let mut buffer = Vec::new();
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if String::from_utf8_lossy(&buffer).contains("first") {
                return true;
            }
            if read_some(&mut stream, &mut buffer).await == 0 {
                return false;
            }
        }
    })
    .await;
    assert_eq!(found, Ok(true), "the first event reached the client while the stream was open");
    drop(stream);
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        while !upstream.seen.sse_client_gone.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(closed.is_ok(), "the upstream stream was closed after the client left");
    front.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_front_stops_and_refuses_new_connections_after_shutdown() {
    let upstream = fake_upstream().await;
    let front = start_front(upstream.upstream()).await;
    let port = front.port();
    assert_eq!(send_raw(port, &get("/api/version", port, "")).await.status, 200);
    front.shutdown().await;
    assert!(TcpStream::connect(addr(port)).await.is_err());
}
