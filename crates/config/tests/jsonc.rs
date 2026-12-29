//! Settings text: JSON with comments and trailing commas, read as the TypeScript loader reads it.

use serde_json::json;
use yukioshi_config::jsonc;

#[test]
fn reads_line_and_block_comments_and_trailing_commas() {
    let value =
        jsonc::parse("// first\n{ /* inline */ \"a\": [1, 2,], // end\n \"b\": {\"c\": true,},\n}")
            .expect("parses");
    assert_eq!(value, json!({ "a": [1, 2], "b": { "c": true } }));
}

#[test]
fn keeps_the_first_place_of_a_repeated_key_and_takes_the_last_value() {
    let value = jsonc::parse(r#"{"a": 1, "b": 2, "a": 3}"#).expect("parses");
    assert_eq!(serde_json::to_string(&value).expect("text"), r#"{"a":3,"b":2}"#);
}

#[test]
fn refuses_unclosed_comments_and_trailing_text() {
    assert!(jsonc::parse("{ /* open").is_err());
    assert!(jsonc::parse("{} {}").is_err());
    assert!(jsonc::parse("{\"a\": }").is_err());
    assert!(jsonc::parse("").is_err());
}

#[test]
fn reports_the_line_and_column_without_echoing_the_text() {
    let error = jsonc::parse("{\n  \"secret-key\": nope\n}").expect_err("refused");
    let message = error.to_string();
    assert!(message.contains("line 2"), "{message}");
    assert!(!message.contains("secret-key"));
}

#[test]
fn accepts_numbers_strings_and_escapes_as_json_does() {
    assert_eq!(
        jsonc::parse(r#"["a\nb", -1.5e2, null, false]"#).expect("parses"),
        json!(["a\nb", -150.0, null, false])
    );
    assert!(jsonc::parse("[01]").is_err());
}
