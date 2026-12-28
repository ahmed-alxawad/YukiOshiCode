//! Compares the Rust rules with goldens made by the real TypeScript code (`tests/golden/make.ts`).
//! Each assertion names the golden file and the case index, so a mismatch is easy to find.

use serde_json::Value;
use yukioshi_server::auth::{Auth, Credential};
use yukioshi_server::config::Secret;
use yukioshi_server::cors::{
    is_allowed_cors_origin, is_allowed_host, is_allowed_request_origin, is_loopback_bind,
};
use yukioshi_server::request_site::{SiteHeaders, decode_uri, rejected};

fn golden(name: &str) -> Value {
    let path = format!("{}/tests/golden/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {path}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("cannot parse {path}: {error}"))
}

fn cases<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn text(case: &Value, key: &str) -> Option<String> {
    case[key].as_str().map(str::to_owned)
}

fn strings(case: &Value, key: &str) -> Vec<String> {
    case[key]
        .as_array()
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

fn expect_bool(case: &Value) -> bool {
    case["expected"].as_bool().unwrap_or_else(|| panic!("golden case without boolean: {case}"))
}

/// Compares every case of one list, counting them so the test can state how many ran.
fn check_each(file: &str, key: &str, mut check: impl FnMut(&Value) -> bool) -> usize {
    let data = golden(file);
    let list = cases(&data, key);
    for (index, case) in list.iter().enumerate() {
        assert!(check(case), "{file} {key} case {index} differs from TypeScript: {case}");
    }
    list.len()
}

#[test]
fn cors_origins_match_typescript() {
    let count = check_each("cors.json", "origin", |case| {
        let cors = strings(case, "cors");
        is_allowed_cors_origin(text(case, "origin").as_deref(), &cors) == expect_bool(case)
    });
    assert!(count >= 100, "too few origin goldens: {count}");
}

#[test]
fn request_origins_match_typescript() {
    // The generator used this fixed allowlist for every request-origin case.
    let cors = [
        "http://192.168.1.10:3001".to_owned(),
        "https://example.com".to_owned(),
        "https://editor.example.com:3000".to_owned(),
    ];
    let count = check_each("cors.json", "requestOrigin", |case| {
        is_allowed_request_origin(
            text(case, "origin").as_deref(),
            text(case, "host").as_deref(),
            &cors,
        ) == expect_bool(case)
    });
    assert!(count >= 100, "too few request-origin goldens: {count}");
}

#[test]
fn loopback_binds_match_typescript() {
    let count = check_each("cors.json", "loopback", |case| {
        is_loopback_bind(text(case, "hostname").as_deref()) == expect_bool(case)
    });
    assert!(count >= 20, "too few loopback goldens: {count}");
}

#[test]
fn hosts_match_typescript() {
    let count = check_each("cors.json", "host", |case| {
        let cors = strings(case, "cors");
        is_allowed_host(text(case, "host").as_deref(), &cors) == expect_bool(case)
    });
    assert!(count >= 80, "too few host goldens: {count}");
}

fn auth_for(config: &Value) -> Auth {
    let password = text(config, "password").unwrap_or_default();
    Auth::new(Secret::new(password), text(config, "username").unwrap_or_default())
}

#[test]
fn authorization_matches_typescript() {
    let data = golden("auth.json");
    let list = cases(&data, "authorized");
    for (index, case) in list.iter().enumerate() {
        let credential = &case["credential"];
        let cred = Credential {
            username: text(credential, "username").unwrap_or_default(),
            password: Secret::new(text(credential, "password").unwrap_or_default()),
        };
        assert_eq!(
            auth_for(&case["config"]).authorized(&cred),
            expect_bool(case),
            "authorized case {index}"
        );
    }
    assert!(list.len() >= 50, "too few authorization goldens: {}", list.len());
}

#[test]
fn session_tokens_match_typescript() {
    let data = golden("auth.json");
    let list = cases(&data, "session");
    for (index, case) in list.iter().enumerate() {
        let token = text(case, "token").unwrap_or_default();
        assert_eq!(
            auth_for(&case["config"]).verify_session(&token),
            expect_bool(case),
            "session case {index}"
        );
    }
    assert!(list.len() >= 100, "too few session goldens: {}", list.len());
}

#[test]
fn session_issue_matches_typescript() {
    let data = golden("auth.json");
    let list = cases(&data, "issueSession");
    for (index, case) in list.iter().enumerate() {
        let now = case["now"].as_u64().unwrap_or(0);
        let issued = auth_for(&case["config"]).issue_session(now);
        assert_eq!(issued, text(case, "expected"), "issueSession case {index}");
    }
    assert!(list.len() >= 20, "too few session issue goldens: {}", list.len());
}

#[test]
fn file_ticket_issue_matches_typescript() {
    let data = golden("auth.json");
    let list = cases(&data, "fileIssue");
    for (index, case) in list.iter().enumerate() {
        let path = text(case, "path").unwrap_or_default();
        let now = case["now"].as_u64().unwrap_or(0);
        let issued = auth_for(&case["config"]).issue_file_ticket(&path, now);
        let expected = &case["expected"];
        match (issued, expected.is_null()) {
            (None, true) => {}
            (Some((ticket, expires)), false) => {
                assert_eq!(Some(ticket), text(expected, "ticket"), "fileIssue case {index} ticket");
                assert_eq!(
                    Some(expires),
                    expected["expires"].as_u64(),
                    "fileIssue case {index} expiry"
                );
            }
            _ => panic!("fileIssue case {index} differs from TypeScript"),
        }
    }
    assert!(list.len() >= 20, "too few file ticket issue goldens: {}", list.len());
}

#[test]
fn file_tickets_match_typescript() {
    let data = golden("auth.json");
    let list = cases(&data, "fileTicket");
    for (index, case) in list.iter().enumerate() {
        let ticket = text(case, "ticket").unwrap_or_default();
        let path = text(case, "path").unwrap_or_default();
        let now = case["now"].as_u64().unwrap_or(0);
        let verified = auth_for(&case["config"]).verify_file_ticket(&ticket, &path, now);
        assert_eq!(verified, expect_bool(case), "fileTicket case {index}");
    }
    assert!(list.len() >= 40, "too few file ticket goldens: {}", list.len());
}

#[test]
fn fetch_metadata_matches_typescript() {
    let data = golden("request-site.json");
    let list = cases(&data, "rejected");
    for (index, case) in list.iter().enumerate() {
        let headers = &case["headers"];
        let site = SiteHeaders {
            sec_fetch_site: headers["sec-fetch-site"].as_str(),
            sec_fetch_mode: headers["sec-fetch-mode"].as_str(),
            origin: headers["origin"].as_str(),
            host: headers["host"].as_str(),
        };
        let url = text(case, "url").unwrap_or_default();
        assert_eq!(rejected(&url, site, &[]), expect_bool(case), "rejected case {index}: {url}");
    }
    assert!(list.len() >= 100, "too few Fetch Metadata goldens: {}", list.len());
}

#[test]
fn decode_uri_matches_javascript() {
    let data = golden("request-site.json");
    let list = cases(&data, "decodeURI");
    for (index, case) in list.iter().enumerate() {
        let input = text(case, "input").unwrap_or_default();
        assert_eq!(decode_uri(&input), text(case, "expected"), "decodeURI case {index}: {input:?}");
    }
    assert!(list.len() >= 30, "too few decodeURI goldens: {}", list.len());
}

#[test]
fn credentials_decode_like_effect_base64() {
    let data = golden("request-site.json");
    let list = cases(&data, "credential");
    for (index, case) in list.iter().enumerate() {
        let input = text(case, "input").unwrap_or_default();
        let decoded = Credential::from_base64(&input);
        // Documented difference: Effect's decoder accepts one trailing newline, which an auth_token can carry through
        // `%0A`. The front refuses it, which fails closed; no other input differs.
        if input.ends_with('\n') && !case["expected"].is_null() {
            assert!(decoded.is_none(), "credential case {index}: trailing newline must be refused");
            continue;
        }
        match (decoded, case["expected"].is_null()) {
            (None, true) => {}
            (Some(found), false) => {
                assert_eq!(
                    Some(found.username),
                    text(&case["expected"], "username"),
                    "credential case {index}"
                );
                assert_eq!(
                    Some(found.password.expose().to_owned()),
                    text(&case["expected"], "password"),
                    "credential case {index} password"
                );
            }
            _ => panic!("credential case {index} differs from TypeScript: {input:?}"),
        }
    }
    assert!(list.len() >= 20, "too few credential goldens: {}", list.len());
    let differences =
        list.iter().filter(|c| text(c, "input").is_some_and(|i| i.ends_with('\n'))).count();
    assert_eq!(differences, 1, "the trailing newline case is the only documented difference");
}
