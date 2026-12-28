//! Classifies IP addresses that a tool or a remote connection must not reach.
//!
//! The address forms are the ones Node's `net.isIP` accepts, checked with the same expressions, so an address the
//! TypeScript calls invalid is refused here too. An address that cannot be read is always refused.

use std::sync::OnceLock;

use regex::Regex;

use crate::js;

const V4: &str = "(?:(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])\\.){3}(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9][0-9]|[0-9])";
const V6_SEGMENT: &str = "(?:[0-9a-fA-F]{1,4})";

// The patterns are fixed in this file. If one ever failed to compile, `None` is stored and every address is refused as
// invalid, which is the safe answer.
fn ipv4_pattern() -> Option<&'static Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(&format!("^{V4}$")).ok()).as_ref()
}

fn ipv6_pattern() -> Option<&'static Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            let s = V6_SEGMENT;
            let body = format!(
                "(?:\
                 (?:{s}:){{7}}(?:{s}|:)|\
                 (?:{s}:){{6}}(?:{V4}|:{s}|:)|\
                 (?:{s}:){{5}}(?::{V4}|(?::{s}){{1,2}}|:)|\
                 (?:{s}:){{4}}(?:(?::{s}){{0,1}}:{V4}|(?::{s}){{1,3}}|:)|\
                 (?:{s}:){{3}}(?:(?::{s}){{0,2}}:{V4}|(?::{s}){{1,4}}|:)|\
                 (?:{s}:){{2}}(?:(?::{s}){{0,3}}:{V4}|(?::{s}){{1,5}}|:)|\
                 (?:{s}:){{1}}(?:(?::{s}){{0,4}}:{V4}|(?::{s}){{1,6}}|:)|\
                 (?::(?:(?::{s}){{0,5}}:{V4}|(?::{s}){{1,7}}|:))\
                 )(?:%[0-9a-zA-Z\\-.:]{{1,}})?"
            );
            Regex::new(&format!("^{body}$")).ok()
        })
        .as_ref()
}

/// Why an address must not be reached, or `None` for a public address. An address that is not an IP address is refused.
pub fn private_address_reason(address: &str) -> Option<String> {
    if ipv4_pattern().is_some_and(|pattern| pattern.is_match(address)) {
        return match parse_ipv4(address) {
            Some(octets) => private_ipv4_reason(octets),
            None => Some("invalid IPv4 address".to_string()),
        };
    }
    if ipv6_pattern().is_some_and(|pattern| pattern.is_match(address)) {
        return private_ipv6_reason(address);
    }
    Some("invalid IP address".to_string())
}

/// True when an address must not be reached.
pub fn is_private_address(address: &str) -> bool {
    private_address_reason(address).is_some()
}

fn parse_ipv4(address: &str) -> Option<[u32; 4]> {
    let mut octets = [0u32; 4];
    let mut count = 0;
    for (index, part) in address.split('.').enumerate() {
        if index >= 4 {
            return None;
        }
        octets[index] = part.parse().ok()?;
        count += 1;
    }
    (count == 4).then_some(octets)
}

fn private_ipv4_reason(octets: [u32; 4]) -> Option<String> {
    let [first, second, third, _] = octets;
    let reason = if first == 0 {
        "unspecified or this-network IPv4 address"
    } else if first == 10 {
        "private IPv4 address"
    } else if first == 127 {
        "IPv4 loopback address"
    } else if first == 100 && (64..=127).contains(&second) {
        "shared IPv4 address"
    } else if first == 169 && second == 254 {
        "IPv4 link-local address"
    } else if (first == 172 && (16..=31).contains(&second)) || (first == 192 && second == 168) {
        "private IPv4 address"
    } else if first == 192 && second == 0 && third == 0 {
        "IETF protocol assignment IPv4 address"
    } else if first == 192 && second == 0 && third == 2 {
        "documentation IPv4 address"
    } else if first == 192 && second == 88 && third == 99 {
        "deprecated 6to4 relay IPv4 address"
    } else if first == 198 && (second == 18 || second == 19) {
        "benchmarking IPv4 address"
    } else if (first == 198 && second == 51 && third == 100)
        || (first == 203 && second == 0 && third == 113)
    {
        "documentation IPv4 address"
    } else if (224..=239).contains(&first) {
        "IPv4 multicast address"
    } else if first >= 240 {
        "reserved IPv4 address"
    } else {
        return None;
    };
    Some(reason.to_string())
}

fn private_ipv6_reason(address: &str) -> Option<String> {
    let Some(words) = ipv6_words(address) else {
        return Some("invalid IPv6 address".to_string());
    };
    let mapped = words[..5].iter().all(|word| *word == 0) && words[5] == 0xffff;
    if mapped {
        let detail = private_ipv4_reason(ipv4_from_words(words[6], words[7]));
        return Some(match detail {
            Some(detail) => format!("IPv4-mapped IPv6 address ({detail})"),
            None => "IPv4-mapped IPv6 address".to_string(),
        });
    }
    let nat64 = words[0] == 0x64 && words[1] == 0xff9b && words[2..6].iter().all(|word| *word == 0);
    let six_to_four = words[0] == 0x2002;
    if nat64 || six_to_four {
        let (high, low) = if nat64 { (words[6], words[7]) } else { (words[1], words[2]) };
        if let Some(detail) = private_ipv4_reason(ipv4_from_words(high, low)) {
            let kind = if nat64 { "NAT64" } else { "6to4" };
            return Some(format!("{kind} IPv6 address embedding {detail}"));
        }
    }
    ipv6_kind_reason(&words).map(str::to_string)
}

// The last checks of the IPv6 classification, in the order the TypeScript uses.
fn ipv6_kind_reason(words: &[u32; 8]) -> Option<&'static str> {
    if words[0] == 0x2001 && words[1] == 0 {
        return Some("Teredo IPv6 address");
    }
    if words.iter().all(|word| *word == 0) {
        return Some("unspecified IPv6 address");
    }
    if words[..7].iter().all(|word| *word == 0) && words[7] == 1 {
        return Some("IPv6 loopback address");
    }
    if words[0] & 0xffc0 == 0xfe80 {
        return Some("IPv6 link-local address");
    }
    if words[0] & 0xfe00 == 0xfc00 {
        return Some("private IPv6 address");
    }
    if words[0] & 0xffc0 == 0xfec0 {
        return Some("IPv6 site-local address");
    }
    if words[0] & 0xff00 == 0xff00 {
        return Some("IPv6 multicast address");
    }
    if words[..6].iter().all(|word| *word == 0) {
        return Some("IPv4-compatible IPv6 address");
    }
    None
}

fn ipv4_from_words(high: u32, low: u32) -> [u32; 4] {
    [high >> 8, high & 0xff, low >> 8, low & 0xff]
}

// Splits an IPv6 address into eight 16-bit words, as the TypeScript does, including its handling of an embedded IPv4
// tail. `None` means the address cannot be read.
fn ipv6_words(input: &str) -> Option<[u32; 8]> {
    let mut address = input.to_lowercase();
    if address.contains('.') {
        let last_colon = address.rfind(':')?;
        let tail = &address[last_colon + 1..];
        let parts: Vec<f64> =
            tail.split('.').map(|part| js::to_number(part).unwrap_or(f64::NAN)).collect();
        if parts.len() != 4 || parts.iter().any(|part| !is_octet(*part)) {
            return None;
        }
        let [a, b, c, d] = [parts[0] as u32, parts[1] as u32, parts[2] as u32, parts[3] as u32];
        address = format!("{}{:x}:{:x}", &address[..=last_colon], (a << 8) | b, (c << 8) | d);
    }
    let groups: Vec<&str> = address.split("::").collect();
    if groups.len() > 2 {
        return None;
    }
    let before: Vec<&str> =
        if groups[0].is_empty() { Vec::new() } else { groups[0].split(':').collect() };
    let after: Vec<&str> = if groups.len() == 2 && !groups[1].is_empty() {
        groups[1].split(':').collect()
    } else {
        Vec::new()
    };
    let missing = 8isize - before.len() as isize - after.len() as isize;
    if (groups.len() == 1 && missing != 0) || (groups.len() == 2 && missing < 1) {
        return None;
    }
    let mut parts: Vec<&str> = before;
    if groups.len() == 2 {
        parts.extend(std::iter::repeat_n("0", missing as usize));
    }
    parts.extend(after);
    if parts.len() != 8 || parts.iter().any(|part| !is_hex_group(part)) {
        return None;
    }
    let mut words = [0u32; 8];
    for (word, part) in words.iter_mut().zip(parts) {
        *word = u32::from_str_radix(part, 16).ok()?;
    }
    Some(words)
}

fn is_octet(value: f64) -> bool {
    value.fract() == 0.0 && (0.0..=255.0).contains(&value)
}

fn is_hex_group(part: &str) -> bool {
    (1..=4).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The message that tells an unattended run why a private request was refused, and how to allow it.
pub fn refusal_text(action: &str, resources: &[&str]) -> String {
    format!(
        "{action} of {} was refused: it resolves to a private or local address. \
         Unattended runs cannot approve that, so it is refused before connecting. \
         To allow private fetches yourself, set \"webfetch\": {{ \"allow_private\": true }} in your global config file; \
         otherwise use a public URL.",
        resources.join(", ")
    )
}
