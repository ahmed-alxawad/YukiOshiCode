//! The generated Rust files and the golden examples match a fresh run of their generators.

use std::path::Path;
use std::process::Command;

fn run_script(script: &str) {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new("bun")
        .arg(script)
        .arg("--check")
        .current_dir(crate_dir)
        .output()
        .expect("bun is on PATH");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{script} --check failed:\n{text}");
    eprintln!("{text}");
}

#[test]
fn generated_rust_matches_a_fresh_run() {
    run_script("generate.ts");
}

#[test]
fn golden_examples_match_a_fresh_run() {
    run_script("tests/golden/make.ts");
}
