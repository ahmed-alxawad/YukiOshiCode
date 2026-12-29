//! Tree-sitter languages for the grammars in `grammars.rs`. A grammar without a Rust crate here returns `None`,
//! and its files are split with the line patterns in `chunk.rs`.

use tree_sitter::Language;

/// The language for a grammar name, or `None` when no Rust grammar is linked for it.
pub fn language_for(name: &str) -> Option<Language> {
    let language = match name {
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "c" => tree_sitter_c::LANGUAGE.into(),
        "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        "c_sharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        "ruby" => tree_sitter_ruby::LANGUAGE.into(),
        "php" => tree_sitter_php::LANGUAGE_PHP.into(),
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        "kotlin" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        "scala" => tree_sitter_scala::LANGUAGE.into(),
        "elixir" => tree_sitter_elixir::LANGUAGE.into(),
        "ocaml" => tree_sitter_ocaml::LANGUAGE_OCAML.into(),
        "zig" => tree_sitter_zig::LANGUAGE.into(),
        "solidity" => tree_sitter_solidity::LANGUAGE.into(),
        "objc" => tree_sitter_objc::LANGUAGE.into(),
        // Vue files use the HTML grammar: its script and style elements are the same blocks as the Vue grammar's.
        "html" | "vue" => tree_sitter_html::LANGUAGE.into(),
        "css" => tree_sitter_css::LANGUAGE.into(),
        "toml" => tree_sitter_toml_ng::LANGUAGE.into(),
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        "elisp" => tree_sitter_elisp::LANGUAGE.into(),
        "dart" => tree_sitter_dart::LANGUAGE.into(),
        _ => return None,
    };
    Some(language)
}

/// Grammar names from `grammars.rs` that have no Rust grammar here, so they use the line patterns.
pub const WITHOUT_RUST_GRAMMAR: &[&str] = &["rescript", "tlaplus", "systemrdl"];
