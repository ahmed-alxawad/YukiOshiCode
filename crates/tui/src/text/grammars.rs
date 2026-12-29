//! The grammar and highlight query of each file type. The queries are the
//! files the TypeScript app uses (`queries/SOURCES.tsv` lists where each one
//! comes from).

use tree_sitter_language::LanguageFn;

pub(super) struct Grammar {
    pub name: &'static str,
    pub language: LanguageFn,
    pub query: &'static str,
}

macro_rules! grammar {
    ($name:literal, $language:expr) => {
        Grammar {
            name: $name,
            language: $language,
            query: include_str!(concat!("../../queries/", $name, "/highlights.scm")),
        }
    };
}

pub(super) const GRAMMARS: &[Grammar] = &[
    grammar!("javascript", tree_sitter_javascript::LANGUAGE),
    grammar!("typescript", tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
    grammar!("typescriptreact", tree_sitter_typescript::LANGUAGE_TSX),
    grammar!("markdown", tree_sitter_md::LANGUAGE),
    grammar!("markdown_inline", tree_sitter_md::INLINE_LANGUAGE),
    grammar!("zig", tree_sitter_zig::LANGUAGE),
    grammar!("agda", tree_sitter_agda::LANGUAGE),
    grammar!("bash", tree_sitter_bash::LANGUAGE),
    grammar!("c", tree_sitter_c::LANGUAGE),
    grammar!("cpp", tree_sitter_cpp::LANGUAGE),
    grammar!("csharp", tree_sitter_c_sharp::LANGUAGE),
    grammar!("css", tree_sitter_css::LANGUAGE),
    grammar!("diff", tree_sitter_diff::LANGUAGE),
    grammar!("elixir", tree_sitter_elixir::LANGUAGE),
    grammar!("fsharp", tree_sitter_fsharp::LANGUAGE_FSHARP),
    grammar!("go", tree_sitter_go::LANGUAGE),
    grammar!("haskell", tree_sitter_haskell::LANGUAGE),
    grammar!("hcl", tree_sitter_hcl::LANGUAGE),
    grammar!("html", tree_sitter_html::LANGUAGE),
    grammar!("java", tree_sitter_java::LANGUAGE),
    grammar!("json", tree_sitter_json::LANGUAGE),
    grammar!("julia", tree_sitter_julia::LANGUAGE),
    grammar!("kotlin", tree_sitter_kotlin_ng::LANGUAGE),
    grammar!("lua", tree_sitter_lua::LANGUAGE),
    grammar!("make", tree_sitter_make::LANGUAGE),
    grammar!("nix", tree_sitter_nix::LANGUAGE),
    grammar!("ocaml", tree_sitter_ocaml::LANGUAGE_OCAML),
    grammar!("php", tree_sitter_php::LANGUAGE_PHP_ONLY),
    grammar!("python", tree_sitter_python::LANGUAGE),
    grammar!("r", tree_sitter_r::LANGUAGE),
    grammar!("ruby", tree_sitter_ruby::LANGUAGE),
    grammar!("rust", tree_sitter_rust::LANGUAGE),
    grammar!("scala", tree_sitter_scala::LANGUAGE),
    grammar!("swift", tree_sitter_swift::LANGUAGE),
    grammar!("toml", tree_sitter_toml_ng::LANGUAGE),
    grammar!("xml", tree_sitter_xml::LANGUAGE_XML),
    grammar!("yaml", tree_sitter_yaml::LANGUAGE),
];
