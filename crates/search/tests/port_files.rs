//! Port of packages/code-search/test/files.test.ts. The TypeScript module resolves wasm files at runtime; in Rust the
//! grammars are linked into the binary, so the wasm-path cases have no equivalent and are not ported.

use std::collections::HashSet;

use yukioshi_search::chunk::chunk_file;
use yukioshi_search::grammars::GRAMMARS;
use yukioshi_search::languages::language_for;

#[test]
fn lists_grammar_names_without_duplicates() {
    let names: Vec<&str> = GRAMMARS.iter().map(|grammar| grammar.name).collect();
    let unique: HashSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len());
}

#[test]
fn every_grammar_with_a_rust_language_loads() {
    for grammar in GRAMMARS {
        if let Some(language) = language_for(grammar.name) {
            let mut parser = tree_sitter::Parser::new();
            assert!(parser.set_language(&language).is_ok(), "{} did not load", grammar.name);
        }
    }
}

#[test]
fn chunking_with_a_grammar_does_not_need_any_file_on_disk() {
    assert!(chunk_file("sample.go", "package main\n").is_ok());
}
