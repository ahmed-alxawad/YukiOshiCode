//! Grammars that split code at declarations, with the node types that start a declaration.
//! The lists are the same as the TypeScript ones, so a split lands on the same lines.
//! Languages without a grammar here, or without a Rust grammar in `languages.rs`, use the line patterns in `chunk.rs`.

use crate::paths::posix_extname;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrammarSpec {
    /// The name, without the "tree-sitter-" prefix that the TypeScript package used for its wasm files.
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    pub declarations: &'static [&'static str],
    /// Elixir has no declaration nodes: def and defmodule are plain calls. For those grammars, a call counts only
    /// when its callee is one of these keywords.
    pub call_keywords: Option<&'static [&'static str]>,
}

const JS_DECLARATIONS: &[&str] = &[
    "class_declaration",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lexical_declaration",
];

const TS_DECLARATIONS: &[&str] = &[
    "class_declaration",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "lexical_declaration",
    "abstract_class_declaration",
    "ambient_declaration",
    "enum_declaration",
    "interface_declaration",
    "type_alias_declaration",
    "internal_module",
    "module",
];

const C_FAMILY_TYPES: &[&str] = &[
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
    "type_definition",
    "function_definition",
];

const CPP_DECLARATIONS: &[&str] = &[
    "struct_specifier",
    "union_specifier",
    "enum_specifier",
    "type_definition",
    "function_definition",
    "class_specifier",
    "namespace_definition",
    "template_declaration",
    "concept_definition",
    "alias_declaration",
];

const KOTLIN_DECLARATIONS: &[&str] =
    &["class_declaration", "object_declaration", "function_declaration", "type_alias"];

pub static GRAMMARS: &[GrammarSpec] = &[
    spec("javascript", &[".js", ".jsx", ".mjs", ".cjs"], JS_DECLARATIONS),
    spec("typescript", &[".ts"], TS_DECLARATIONS),
    spec("tsx", &[".tsx"], TS_DECLARATIONS),
    spec("python", &[".py"], &["class_definition", "function_definition", "decorated_definition"]),
    spec("go", &[".go"], &["function_declaration", "method_declaration", "type_declaration"]),
    spec(
        "rust",
        &[".rs"],
        &[
            "function_item",
            "struct_item",
            "enum_item",
            "union_item",
            "trait_item",
            "impl_item",
            "mod_item",
            "type_item",
            "const_item",
            "static_item",
            "macro_definition",
        ],
    ),
    spec(
        "java",
        &[".java"],
        &[
            "class_declaration",
            "interface_declaration",
            "enum_declaration",
            "record_declaration",
            "annotation_type_declaration",
            "method_declaration",
            "constructor_declaration",
            "module_declaration",
        ],
    ),
    spec("c", &[".c"], C_FAMILY_TYPES),
    spec("cpp", &[".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx", ".h"], CPP_DECLARATIONS),
    spec(
        "c_sharp",
        &[".cs"],
        &[
            "class_declaration",
            "struct_declaration",
            "interface_declaration",
            "enum_declaration",
            "record_declaration",
            "record_struct_declaration",
            "namespace_declaration",
            "file_scoped_namespace_declaration",
            "method_declaration",
            "constructor_declaration",
            "property_declaration",
            "delegate_declaration",
        ],
    ),
    spec("ruby", &[".rb"], &["class", "module", "method", "singleton_method"]),
    spec(
        "php",
        &[".php"],
        &[
            "class_declaration",
            "interface_declaration",
            "trait_declaration",
            "enum_declaration",
            "function_definition",
            "method_declaration",
            "namespace_definition",
        ],
    ),
    spec(
        "swift",
        &[".swift"],
        &[
            "class_declaration",
            "protocol_declaration",
            "function_declaration",
            "init_declaration",
            "deinit_declaration",
            "subscript_declaration",
            "typealias_declaration",
        ],
    ),
    spec("kotlin", &[".kt", ".kts"], KOTLIN_DECLARATIONS),
    spec(
        "scala",
        &[".scala"],
        &[
            "class_definition",
            "object_definition",
            "trait_definition",
            "function_definition",
            "function_declaration",
            "type_definition",
            "package_object",
        ],
    ),
    spec(
        "dart",
        &[".dart"],
        &[
            "class_definition",
            "mixin_declaration",
            "extension_declaration",
            "extension_type_declaration",
            "enum_declaration",
            "function_signature",
            "method_signature",
            "type_alias",
        ],
    ),
    GrammarSpec {
        name: "elixir",
        extensions: &[".ex", ".exs"],
        declarations: &["call"],
        call_keywords: Some(&[
            "defmodule",
            "def",
            "defp",
            "defmacro",
            "defmacrop",
            "defprotocol",
            "defimpl",
        ]),
    },
    spec(
        "ocaml",
        &[".ml", ".mli"],
        &[
            "value_definition",
            "module_definition",
            "module_type_definition",
            "type_definition",
            "class_definition",
            "class_type_definition",
            "exception_definition",
        ],
    ),
    spec(
        "zig",
        &[".zig"],
        &[
            "function_declaration",
            "struct_declaration",
            "enum_declaration",
            "union_declaration",
            "error_set_declaration",
            "test_declaration",
            "comptime_declaration",
            "variable_declaration",
        ],
    ),
    spec(
        "solidity",
        &[".sol"],
        &[
            "contract_declaration",
            "interface_declaration",
            "library_declaration",
            "struct_declaration",
            "enum_declaration",
            "function_definition",
            "modifier_definition",
            "constructor_definition",
            "event_definition",
            "error_declaration",
        ],
    ),
    spec(
        "objc",
        &[".m"],
        &[
            "class_interface",
            "implementation_definition",
            "protocol_declaration",
            "method_definition",
            "function_definition",
            "struct_declaration",
        ],
    ),
    spec("vue", &[".vue"], &["script_element", "style_element", "template_element"]),
    spec("html", &[".html", ".htm"], &["script_element", "style_element"]),
    spec("css", &[".css"], &["rule_set", "at_rule"]),
    spec("toml", &[".toml"], &["table", "table_array_element"]),
    spec("bash", &[".sh", ".bash", ".zsh"], &["function_definition"]),
    spec("elisp", &[".el"], &["function_definition", "macro_definition"]),
    spec(
        "rescript",
        &[".res", ".resi"],
        &["let_declaration", "module_declaration", "type_declaration", "external_declaration"],
    ),
    spec(
        "tlaplus",
        &[".tla"],
        &[
            "module_definition",
            "operator_definition",
            "pcal_procedure",
            "pcal_macro",
            "constant_declaration",
            "variable_declaration",
        ],
    ),
    spec(
        "systemrdl",
        &[".rdl"],
        &[
            "component_def",
            "component_named_def",
            "component_anon_def",
            "struct_def",
            "property_definition",
        ],
    ),
];

const fn spec(
    name: &'static str,
    extensions: &'static [&'static str],
    declarations: &'static [&'static str],
) -> GrammarSpec {
    GrammarSpec { name, extensions, declarations, call_keywords: None }
}

/// The grammar for a file path, or `None` when the file needs the line patterns.
pub fn grammar_for_path(rel_path: &str) -> Option<&'static GrammarSpec> {
    let extension = posix_extname(rel_path).to_lowercase();
    GRAMMARS.iter().find(|grammar| grammar.extensions.contains(&extension.as_str()))
}
