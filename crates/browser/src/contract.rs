//! The contract between the browser tools and the program that starts them: which tool does what,
//! which permission it asks for, the settings key that switches the browser on, and how a grant of
//! a local address is written. The TypeScript side follows these rules; the tests here fail when a
//! rule is broken, so a change to one rule has to change the others too.

use std::fmt;

use serde_json::Value;

/// The settings key that switches browser control on. It is off by default, and only the user's own
/// configuration may set it: an untrusted project's `browser` key is dropped before it is read
/// (packages/opencode/src/config/config.ts, the untrusted project branch, around line 598).
pub const SETTING_KEY: &str = "browser";

/// The permission action that every browser tool asks for, as the 2.6.7 plugin names it
/// (packages/plugin-browser/src/connection.ts, `action: "browser"`).
pub const PERMISSION_ACTION: &str = "browser";

/// What a tool does, which decides what it asks the user for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Looks at the page or moves within what is open. Nothing leaves the browser.
    Look,
    /// Can submit, buy, delete or upload through the page. Asks every time.
    Act,
    /// Opens an address. Asks once per host and port.
    Open,
}

/// One tool and its kind. The names and the `effect` flags must match `tools::specs()`; a test checks it.
const TOOLS: &[(&str, Kind)] = &[
    ("open", Kind::Open),
    ("read", Kind::Look),
    ("click", Kind::Act),
    // Typing only fills a field. Submitting it takes a press or a click, and those ask.
    ("type", Kind::Look),
    ("press", Kind::Act),
    ("select", Kind::Act),
    ("check", Kind::Act),
    ("scroll", Kind::Look),
    ("wait", Kind::Look),
    ("back", Kind::Look),
    ("screenshot", Kind::Look),
    ("tabs", Kind::Look),
    ("close", Kind::Look),
];

/// The permission a call needs. Its `resource()` is the string a rule names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permission {
    Look,
    Act,
    Open { host: String, port: u16 },
}

impl Permission {
    /// The resource of the permission under `PERMISSION_ACTION`, e.g. `open:example.com:443`.
    /// IPv6 hosts are written in brackets, so that the colons of the address are not read as separators.
    pub fn resource(&self) -> String {
        match self {
            Self::Look => "look".to_string(),
            Self::Act => "act".to_string(),
            Self::Open { host, port } if host.contains(':') => format!("open:[{host}]:{port}"),
            Self::Open { host, port } => format!("open:{host}:{port}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    UnknownTool(String),
    BadAddress(String),
    BadGrant(String),
    BadEnvironment(String),
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTool(name) => write!(f, "no browser tool named '{name}'"),
            Self::BadAddress(why) => write!(f, "address refused: {why}"),
            Self::BadGrant(why) => write!(f, "grant refused: {why}"),
            Self::BadEnvironment(why) => write!(f, "start setting refused: {why}"),
        }
    }
}

impl std::error::Error for ContractError {}

pub fn kind(tool: &str) -> Option<Kind> {
    TOOLS.iter().find(|(name, _)| *name == tool).map(|(_, kind)| *kind)
}

/// Whether a tool can have an effect outside the browser, so that the client asks first.
pub fn has_effect(tool: &str) -> bool {
    kind(tool) == Some(Kind::Act)
}

/// The permission a call of `tool` with `args` needs.
pub fn permission(tool: &str, args: &Value) -> Result<Permission, ContractError> {
    match kind(tool).ok_or_else(|| ContractError::UnknownTool(tool.to_string()))? {
        Kind::Look => Ok(Permission::Look),
        Kind::Act => Ok(Permission::Act),
        Kind::Open => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| ContractError::BadAddress("no url".to_string()))?;
            let (host, port) = open_target(url)?;
            Ok(Permission::Open { host, port })
        }
    }
}

/// The host and port that an `open` address goes to: http or https only, the port given or the
/// scheme's default, no user name, no spaces. The host is lower case without a final dot.
pub fn open_target(url: &str) -> Result<(String, u16), ContractError> {
    let refuse = |why: &str| ContractError::BadAddress(format!("{why} ({url})"));
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(refuse("spaces or control characters"));
    }
    let (default_port, rest) = if let Some(rest) = url.strip_prefix("http://") {
        (80, rest)
    } else if let Some(rest) = url.strip_prefix("https://") {
        (443, rest)
    } else {
        return Err(refuse("only http and https"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(refuse("no host"));
    }
    if authority.contains('@') {
        return Err(refuse("user name in the address"));
    }
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner.split_once(']').ok_or_else(|| refuse("bad IPv6 address"))?;
            let port = match after {
                "" => default_port,
                _ => port_of(after.strip_prefix(':').ok_or_else(|| refuse("bad port"))?)
                    .map_err(|_| refuse("bad port"))?,
            };
            (host, port)
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, port_of(port).map_err(|_| refuse("bad port"))?),
            None => (authority, default_port),
        },
    };
    Ok((normalize_host(host).map_err(|_| refuse("bad host name"))?, port))
}

/// Reads one grant, `host:port` or `[ipv6]:port`, as the owner gives it at start.
pub fn parse_grant(text: &str) -> Result<(String, u16), ContractError> {
    let refuse = |why: &str| ContractError::BadGrant(format!("{why} ({text})"));
    let (host, port) = text.rsplit_once(':').ok_or_else(|| refuse("expected host:port"))?;
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    Ok((
        normalize_host(host).map_err(|_| refuse("bad host name"))?,
        port_of(port).map_err(|_| refuse("bad port"))?,
    ))
}

/// The grant argument as TypeScript writes it: `--grant <host>:<port>`, one per granted address.
pub const GRANT_FLAG: &str = "--grant";

/// The start arguments that give the browser the user's time zone and language, and its window size.
/// TypeScript passes them from the user's machine; a project, a page or a tool call never does.
pub const TIME_ZONE_FLAG: &str = "--time-zone";
pub const LANGUAGE_FLAG: &str = "--language";
pub const VIEWPORT_FLAG: &str = "--viewport";

/// The window size of a page when none is given. Fixed, so no page learns the size of the screen.
pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 800;

/// The time zone, language and window size that every page of the browser sees. `None` keeps the
/// browser's own value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    /// An IANA name such as `Europe/Berlin`, as `Intl` reports it.
    pub time_zone: Option<String>,
    /// A language tag such as `en-US`, as `navigator.language` reports it.
    pub language: Option<String>,
    pub width: u32,
    pub height: u32,
}

impl Default for Environment {
    fn default() -> Self {
        Self { time_zone: None, language: None, width: DEFAULT_WIDTH, height: DEFAULT_HEIGHT }
    }
}

impl Environment {
    /// Checks the values as the flags would have. A library caller sets the fields directly, so
    /// the browser checks them again when it starts.
    pub fn check(&self) -> Result<(), ContractError> {
        if let Some(zone) = &self.time_zone {
            check_time_zone(zone)?;
        }
        if let Some(language) = &self.language {
            check_language(language)?;
        }
        check_size(self.width, self.height)
    }
}

fn refuse_environment(why: &str, text: &str) -> ContractError {
    ContractError::BadEnvironment(format!("{why} ({text})"))
}

/// Reads a time zone name such as `Europe/Berlin` or `UTC`: letters, digits, `/`, `_`, `-` and `+`.
pub fn parse_time_zone(text: &str) -> Result<String, ContractError> {
    check_time_zone(text)?;
    Ok(text.to_owned())
}

fn check_time_zone(text: &str) -> Result<(), ContractError> {
    let plain = text.len() <= 64
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
        && !text.contains("//");
    if plain {
        Ok(())
    } else {
        Err(refuse_environment("expected a time zone name such as Europe/Berlin", text))
    }
}

/// Reads a language tag such as `en-US`: a primary subtag of two or three letters, then subtags of
/// one to eight letters or digits.
pub fn parse_language(text: &str) -> Result<String, ContractError> {
    check_language(text)?;
    Ok(text.to_owned())
}

fn check_language(text: &str) -> Result<(), ContractError> {
    let mut parts = text.split('-');
    let primary = parts.next().unwrap_or_default();
    let primary_ok =
        (2..=3).contains(&primary.len()) && primary.bytes().all(|b| b.is_ascii_alphabetic());
    let rest_ok = parts.all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    if primary_ok && rest_ok && text.len() <= 35 {
        Ok(())
    } else {
        Err(refuse_environment("expected a language tag such as en-US", text))
    }
}

/// Reads a window size as `WIDTHxHEIGHT`, for example `1280x800`.
pub fn parse_viewport(text: &str) -> Result<(u32, u32), ContractError> {
    let (width, height) =
        text.split_once('x').ok_or_else(|| refuse_environment("expected WIDTHxHEIGHT", text))?;
    let number = |part: &str| -> Option<u32> {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            None
        } else {
            part.parse().ok()
        }
    };
    let (Some(width), Some(height)) = (number(width), number(height)) else {
        return Err(refuse_environment("expected WIDTHxHEIGHT in whole numbers", text));
    };
    check_size(width, height)?;
    Ok((width, height))
}

/// A window from 200 to 7680 wide and 200 to 4320 high.
fn check_size(width: u32, height: u32) -> Result<(), ContractError> {
    if (200..=7680).contains(&width) && (200..=4320).contains(&height) {
        Ok(())
    } else {
        Err(refuse_environment(
            "the window must be 200 to 7680 wide and 200 to 4320 high",
            &format!("{width}x{height}"),
        ))
    }
}

/// Client-only requests. They are not tools: they are not in `tools/list`, and a `tools/call` with
/// one of these names is refused like any unknown tool. Only the client (TypeScript) sends them.
pub const EFFECT_METHOD: &str = "yukioshi/effect";
pub const GRANT_METHOD: &str = "yukioshi/grant";
/// Fills a saved sign-in into the page (`{"origin", "password"}`). Sent only by the client, after the user's
/// answer; see `login`. The model has no tool for it.
pub const LOGIN_METHOD: &str = "yukioshi/login";
/// The user takes the browser over (`{"held": true}`: it is shown, and the model's calls are refused
/// until it is given back) or gives it back (`{"held": false}`). Sent only by the client, after the
/// user's own answer. The model has no tool for it, so it can never take or return the browser.
pub const HANDOFF_METHOD: &str = "yukioshi/handoff";

/// Key in the request's `_meta` that the client sets when the user approved the call. The model
/// writes tool arguments only, so it cannot set this key.
pub const APPROVED_META: &str = "yukioshi/approved";

/// Whether typing into the element asks the user. `node` is the element as `DOM.describeNode`
/// returns it. Passwords, payment and one-time-code fields ask, and so does an element whose kind is
/// unknown (a null node). A plain text field does not ask: typing alone cannot submit a form.
pub fn typing_asks(node: &Value) -> bool {
    if crate::outline::field_kind(node) == crate::outline::FieldKind::Hidden {
        return true;
    }
    let attributes = node.get("attributes").and_then(Value::as_array);
    let hints = attributes
        .and_then(|flat| {
            flat.chunks(2).find(|pair| pair.first().and_then(Value::as_str) == Some("autocomplete"))
        })
        .and_then(|pair| pair.get(1)?.as_str())
        .unwrap_or_default();
    hints.split_whitespace().any(|token| {
        matches!(token, "one-time-code" | "current-password" | "new-password")
            || token.starts_with("cc-")
    })
}

/// Whether a call must be refused: it asks the user (see `tools::asks`) and the client did not
/// approve it in `_meta`. Fails closed: a call that asks is refused unless the client says it asked.
pub fn refuses_unapproved(asks: bool, approved: bool) -> bool {
    asks && !approved
}

/// Whether the request's `_meta` carries the client's approval.
pub fn is_approved(meta: Option<&Value>) -> bool {
    meta.and_then(|meta| meta.get(APPROVED_META)).and_then(Value::as_bool) == Some(true)
}

/// Reads the grant of a `yukioshi/grant` request: `{"host": "127.0.0.1", "port": 8080}`.
pub fn grant_from_request(params: &Value) -> Result<(String, u16), ContractError> {
    let refuse = |why: &str| ContractError::BadGrant(why.to_string());
    let host = params.get("host").and_then(Value::as_str).ok_or_else(|| refuse("no host"))?;
    let port = params.get("port").and_then(Value::as_u64).ok_or_else(|| refuse("no port"))?;
    let port = u16::try_from(port).map_err(|_| refuse("port out of range"))?;
    let text =
        if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    parse_grant(&text)
}

/// A port of digits only, from 1 to 65535.
fn port_of(text: &str) -> Result<u16, ()> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    match text.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(()),
    }
}

/// Lower case letters, digits, dots, dashes, underscores and colons (IPv6). A final dot is dropped.
/// Zone ids (`%`) and everything else are refused.
fn normalize_host(host: &str) -> Result<String, ()> {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let plain = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'));
    if plain { Ok(host) } else { Err(()) }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::tools;

    #[test]
    fn every_tool_has_one_kind_and_the_effect_flag_of_the_tool_list() {
        let specs = tools::specs();
        assert_eq!(TOOLS.len(), specs.len());
        for spec in specs {
            assert!(kind(spec.name).is_some(), "no kind for {}", spec.name);
            assert_eq!(has_effect(spec.name), spec.effect, "effect of {} differs", spec.name);
        }
    }

    #[test]
    fn only_submitting_tools_ask_for_an_action() {
        for name in ["click", "press", "select", "check"] {
            assert_eq!(permission(name, &json!({})), Ok(Permission::Act), "{name}");
        }
        for name in ["read", "type", "scroll", "wait", "back", "screenshot", "tabs", "close"] {
            assert_eq!(permission(name, &json!({})), Ok(Permission::Look), "{name}");
        }
    }

    #[test]
    fn open_asks_for_the_host_and_port() {
        let got = permission("open", &json!({"url": "https://Example.com/a?b=1"})).unwrap();
        assert_eq!(got.resource(), "open:example.com:443");
        let got = permission("open", &json!({"url": "http://127.0.0.1:8080/x"})).unwrap();
        assert_eq!(got.resource(), "open:127.0.0.1:8080");
        let got = permission("open", &json!({"url": "http://[::1]:9000/"})).unwrap();
        assert_eq!(got.resource(), "open:[::1]:9000");
        let got = permission("open", &json!({"url": "http://example.com"})).unwrap();
        assert_eq!(got.resource(), "open:example.com:80");
    }

    #[test]
    fn open_refuses_other_addresses() {
        for url in [
            "file:///etc/passwd",
            "ftp://example.com/",
            "HTTPS://example.com/",
            "http://user:secret@example.com/",
            "http://example.com:notaport/",
            "http://example.com:0/",
            "http://example.com:70000/",
            "http://example.com:+80/",
            "https:///path",
            "http://[::1/",
            "http://fe80::1%eth0/",
            "http://exa mple.com/",
        ] {
            assert!(open_target(url).is_err(), "accepted {url}");
        }
    }

    #[test]
    fn open_without_url_is_refused() {
        assert!(permission("open", &json!({})).is_err());
    }

    #[test]
    fn unknown_tools_are_refused() {
        assert_eq!(
            permission("download", &json!({})),
            Err(ContractError::UnknownTool("download".into()))
        );
        assert_eq!(kind("download"), None);
    }

    #[test]
    fn grants_are_host_and_port() {
        assert_eq!(parse_grant("127.0.0.1:8080"), Ok(("127.0.0.1".to_string(), 8080)));
        assert_eq!(parse_grant("[::1]:9000"), Ok(("::1".to_string(), 9000)));
        assert_eq!(parse_grant("LocalHost.:3000"), Ok(("localhost".to_string(), 3000)));
        assert!(parse_grant("localhost").is_err());
        assert!(parse_grant("localhost:0").is_err());
        assert!(parse_grant(":3000").is_err());
    }

    #[test]
    fn a_grant_matches_the_open_permission_of_the_same_address() {
        let (host, port) = parse_grant("127.0.0.1:8080").unwrap();
        let asked = permission("open", &json!({"url": "http://127.0.0.1:8080/"})).unwrap();
        assert_eq!(asked, Permission::Open { host, port });
    }
}

#[cfg(test)]
mod approval_tests {
    use serde_json::json;

    use super::*;
    use crate::tools;

    fn input(kind: &str, autocomplete: Option<&str>) -> Value {
        let mut attributes = vec![json!("type"), json!(kind)];
        if let Some(hints) = autocomplete {
            attributes.extend([json!("autocomplete"), json!(hints)]);
        }
        json!({"nodeName": "INPUT", "attributes": attributes})
    }

    #[test]
    fn typing_into_a_password_or_payment_field_asks() {
        assert!(typing_asks(&input("password", None)));
        assert!(typing_asks(&input("text", Some("cc-number"))));
        assert!(typing_asks(&input("text", Some("username current-password"))));
        assert!(typing_asks(&input("text", Some("new-password"))));
        assert!(typing_asks(&input("text", Some("one-time-code"))));
        let textarea = json!({"nodeName": "TEXTAREA", "attributes": ["autocomplete", "cc-csc"]});
        assert!(typing_asks(&textarea));
    }

    #[test]
    fn typing_into_an_unknown_element_asks() {
        assert!(typing_asks(&Value::Null));
        assert!(typing_asks(&json!({"nodeName": "DIV"})));
    }

    #[test]
    fn typing_into_a_plain_field_does_not_ask() {
        assert!(!typing_asks(&input("text", None)));
        assert!(!typing_asks(&input("search", Some("off"))));
        assert!(!typing_asks(&json!({"nodeName": "TEXTAREA", "attributes": []})));
    }

    #[test]
    fn a_call_that_asks_is_refused_unless_approved() {
        assert!(refuses_unapproved(true, false));
        assert!(!refuses_unapproved(true, true));
        assert!(!refuses_unapproved(false, false));
    }

    #[test]
    fn only_a_boolean_true_in_meta_is_an_approval() {
        let approved = json!({"yukioshi/approved": true});
        assert!(is_approved(Some(&approved)));
        assert!(!is_approved(Some(&json!({"yukioshi/approved": "true"}))));
        assert!(!is_approved(Some(&json!({}))));
        assert!(!is_approved(None));
    }

    #[test]
    fn grants_come_from_host_and_port_fields() {
        assert_eq!(
            grant_from_request(&json!({"host": "127.0.0.1", "port": 8080})),
            Ok(("127.0.0.1".to_string(), 8080))
        );
        assert_eq!(
            grant_from_request(&json!({"host": "::1", "port": 9000})),
            Ok(("::1".to_string(), 9000))
        );
        assert!(grant_from_request(&json!({"host": "localhost"})).is_err());
        assert!(grant_from_request(&json!({"host": "localhost", "port": 0})).is_err());
        assert!(grant_from_request(&json!({"host": "localhost", "port": 70000})).is_err());
        assert!(grant_from_request(&json!({"host": "a b", "port": 80})).is_err());
    }

    #[test]
    fn client_requests_are_not_tools() {
        assert!(!tools::tool_names().contains(&EFFECT_METHOD));
        assert!(!tools::tool_names().contains(&GRANT_METHOD));
        assert_eq!(kind(GRANT_METHOD), None);
    }
}
