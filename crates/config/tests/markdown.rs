//! Ported from packages/core/test/config/markdown*.test.ts: front matter of agent and command files.

use serde_json::json;
use yukioshi_config::markdown::{self, Markdown};

fn parse(text: &str) -> Markdown {
    markdown::parse(text).expect("front matter parses")
}

#[test]
fn recovers_unquoted_colon_frontmatter_via_the_repair() {
    let parsed = parse(
        "---\ndescription: Use when the user needs to crawl pages. Keywords: crawl, scrape\n---\nbody",
    );
    assert_eq!(
        parsed.data["description"],
        "Use when the user needs to crawl pages. Keywords: crawl, scrape"
    );
    assert_eq!(parsed.content.trim(), "body");
}

#[test]
fn recovers_a_value_that_starts_with_a_bracketed_tag() {
    let parsed = parse("---\ndescription: [Team] Does a thing\ntools: [read, edit]\n---\nbody");
    assert_eq!(parsed.data["description"], "[Team] Does a thing");
    assert_eq!(parsed.data["tools"], json!(["read", "edit"]));
}

#[test]
fn preserves_flow_mappings_and_sequences_when_repairing_another_field() {
    let parsed = parse(
        "---\ndescription: Review changes. Keywords: review, audit\nmodel: { providerID: example, model: chat, variant: high }\n\
         tools: { edit: false }\nmetadata: { \"yukioshi/autoinvoke\": false }\n\
         permissions: [{ action: edit, resource: \"*\", effect: deny }]\n---\nbody",
    );
    assert_eq!(parsed.data["description"], "Review changes. Keywords: review, audit");
    assert_eq!(
        parsed.data["model"],
        json!({ "providerID": "example", "model": "chat", "variant": "high" })
    );
    assert_eq!(parsed.data["tools"], json!({ "edit": false }));
    assert_eq!(parsed.data["metadata"], json!({ "yukioshi/autoinvoke": false }));
    assert_eq!(
        parsed.data["permissions"],
        json!([{ "action": "edit", "resource": "*", "effect": "deny" }])
    );
}

#[test]
fn preserves_nested_flow_collections_quoted_delimiters_and_inline_comments() {
    let parsed = parse(
        "---\ndescription: Review changes. Keywords: review, audit\nnested: [[read], [edit]]\n\
         tools: [read, edit] # comment: with colon\nquoted: [\"a]b\", 'c''}d', don't]\n---\nbody",
    );
    assert_eq!(parsed.data["nested"], json!([["read"], ["edit"]]));
    assert_eq!(parsed.data["tools"], json!(["read", "edit"]));
    assert_eq!(parsed.data["quoted"], json!(["a]b", "c'}d", "don't"]));
}

#[test]
fn preserves_multi_line_flow_collections_while_repairing_fields_around_them() {
    let parsed = parse(
        "---\ndescription: Review changes. Keywords: review, audit\nmodel: { providerID: example, # note: don't close } here\n  model: chat,\n  variant: high\n} # trailing: comment\n\
         permissions: [{ action: edit,\nresource: \"*\",\neffect: deny }]\nnote: Remember: check tests\n---\nbody",
    );
    assert_eq!(
        parsed.data["model"],
        json!({ "providerID": "example", "model": "chat", "variant": "high" })
    );
    assert_eq!(
        parsed.data["permissions"],
        json!([{ "action": "edit", "resource": "*", "effect": "deny" }])
    );
    assert_eq!(parsed.data["note"], "Remember: check tests");
}

#[test]
fn recovers_leading_bracketed_and_braced_tags_with_colons_or_apostrophes() {
    let parsed = parse(
        "---\ndescription: [Team: Core] Does a thing\nsummary: {Team} Review changes\nowner: [User's] Follow up\n\
         model: { providerID: example, model: chat }\n---\nbody",
    );
    assert_eq!(parsed.data["description"], "[Team: Core] Does a thing");
    assert_eq!(parsed.data["summary"], "{Team} Review changes");
    assert_eq!(parsed.data["owner"], "[User's] Follow up");
    assert_eq!(parsed.data["model"], json!({ "providerID": "example", "model": "chat" }));
}

#[test]
fn preserves_flow_collections_with_crlf_line_endings() {
    let parsed = parse(
        "---\r\ndescription: Review changes. Keywords: review, audit\r\nmodel: { providerID: example, model: chat }\r\n---\r\nbody",
    );
    assert_eq!(parsed.data["description"], "Review changes. Keywords: review, audit");
    assert_eq!(parsed.data["model"], json!({ "providerID": "example", "model": "chat" }));
}

#[test]
fn keeps_block_scalar_headers_with_commented_colons() {
    let parsed = parse(
        "---\ndescription: Review changes. Keywords: review, audit\nprompt: |- # see: docs\n  Review carefully.\n---\nbody",
    );
    assert_eq!(parsed.data["description"], "Review changes. Keywords: review, audit");
    assert_eq!(parsed.data["prompt"], "Review carefully.");
}

#[test]
fn still_fails_on_unclosed_or_mismatched_flow_collections() {
    assert!(markdown::parse("---\nmodel: { providerID: example\n---\nbody").is_err());
    assert!(markdown::parse("---\ndescription: [Tag} text\n---\nbody").is_err());
    assert!(markdown::parse("---\ndescription: [unclosed\n---\nbody").is_err());
    assert!(markdown::parse_option("---\ndescription: [unclosed\n---\nbody").is_none());
}

#[test]
fn plain_content_without_front_matter_is_only_body() {
    let parsed = parse("just body");
    assert_eq!(parsed.content, "just body");
    assert!(parsed.data.is_empty());
}

#[test]
fn javascript_front_matter_is_refused_and_never_read() {
    for marker in ["js", "javascript"] {
        let content = format!("---{marker}\n{{ description: (globalThis.x = true) }}\n---\nbody");
        let error = markdown::parse(&content).expect_err("refused");
        assert!(error.to_string().contains("Only YAML front matter is supported"), "{error}");
        assert!(markdown::parse_option(&content).is_none());
    }
    assert_eq!(parse("---\ndescription: hi\n---\nbody").data["description"], "hi");
}

#[test]
fn join_legacy_variant_joins_a_separate_variant_into_the_model() {
    let mut data =
        json!({ "model": "a/b", "variant": "high" }).as_object().cloned().expect("object");
    markdown::join_legacy_variant(&mut data);
    assert_eq!(data["model"], "a/b#high");
    let mut embedded =
        json!({ "model": "a/b#low", "variant": "high" }).as_object().cloned().expect("object");
    markdown::join_legacy_variant(&mut embedded);
    assert_eq!(embedded["model"], "a/b#low");
}

#[test]
fn date_mapping_keys_are_refused_because_their_text_depends_on_the_time_zone() {
    assert!(yukioshi_config::markdown::parse("---\n2026-12-29: date key\n---\nbody").is_err());
}
