//! Helpers shared by the test files: loading the golden cases and reporting differences.
#![allow(dead_code)]

use serde::de::DeserializeOwned;
use yukioshi_permission::Platform;

/// Parses a golden file that the TypeScript generator wrote.
pub fn load<T: DeserializeOwned>(text: &str) -> T {
    match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => panic!("the golden file does not parse: {error}"),
    }
}

/// The platform name the golden files use, as `process.platform` names it.
pub fn platform(name: &str) -> Platform {
    match name {
        "linux" => Platform::Linux,
        "win32" => Platform::Windows,
        "darwin" => Platform::Darwin,
        other => panic!("unknown platform in a golden file: {other}"),
    }
}

/// Fails the test with the first differences when any case gives another answer than the TypeScript did.
pub fn assert_no_differences(name: &str, cases: usize, differences: &[String]) {
    assert!(
        differences.is_empty(),
        "{name}: {} of {cases} golden cases differ from the TypeScript; first ones:\n{}",
        differences.len(),
        differences.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
}
