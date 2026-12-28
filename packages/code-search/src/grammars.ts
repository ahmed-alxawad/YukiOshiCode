import path from "node:path"

/**
 * Grammars left out, with the reason:
 * - lua: the bundled wasm rejects valid Lua such as "local x = 1", so it keeps the regex fallback.
 * - elm: the bundled wasm uses ABI 12, which web-tree-sitter 0.25 cannot load (it needs 13 to 15).
 * - ql: the bundled wasm fails to load.
 * - json, yaml, embedded_template: data formats or templates, not source code.
 *
 * A tree-sitter grammar shipped in tree-sitter-wasms, and the node types that
 * start a declaration. Chunks are split just before these nodes, so a split never
 * cuts through a function or type. Lists were written from each grammar's own
 * node types, not copied from query files.
 */
export interface GrammarSpec {
  /** File name without the "tree-sitter-" prefix and ".wasm" suffix. */
  readonly name: string
  readonly extensions: readonly string[]
  readonly declarations: readonly string[]
  /**
   * Elixir has no declaration nodes: def and defmodule are plain calls. For those
   * grammars, a "call" node counts only when its callee is one of these keywords.
   */
  readonly callKeywords?: readonly string[]
}

const JS_DECLARATIONS = [
  "class_declaration", "function_declaration", "generator_function_declaration",
  "method_definition", "lexical_declaration",
]

const TS_DECLARATIONS = [
  ...JS_DECLARATIONS, "abstract_class_declaration", "ambient_declaration",
  "enum_declaration", "interface_declaration", "type_alias_declaration", "internal_module", "module",
]

const C_FAMILY_TYPES = ["struct_specifier", "union_specifier", "enum_specifier", "type_definition", "function_definition"]

export const GRAMMARS: readonly GrammarSpec[] = [
  { name: "javascript", extensions: [".js", ".jsx", ".mjs", ".cjs"], declarations: JS_DECLARATIONS },
  { name: "typescript", extensions: [".ts"], declarations: TS_DECLARATIONS },
  { name: "tsx", extensions: [".tsx"], declarations: TS_DECLARATIONS },
  {
    name: "python", extensions: [".py"],
    declarations: ["class_definition", "function_definition", "decorated_definition"],
  },
  { name: "go", extensions: [".go"], declarations: ["function_declaration", "method_declaration", "type_declaration"] },
  {
    name: "rust", extensions: [".rs"],
    declarations: [
      "function_item", "struct_item", "enum_item", "union_item", "trait_item", "impl_item",
      "mod_item", "type_item", "const_item", "static_item", "macro_definition",
    ],
  },
  {
    name: "java", extensions: [".java"],
    declarations: [
      "class_declaration", "interface_declaration", "enum_declaration", "record_declaration",
      "annotation_type_declaration", "method_declaration", "constructor_declaration", "module_declaration",
    ],
  },
  { name: "c", extensions: [".c"], declarations: C_FAMILY_TYPES },
  {
    // .h is included here because C++ headers are common and the C++ grammar accepts plain C.
    name: "cpp", extensions: [".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx", ".h"],
    declarations: [
      ...C_FAMILY_TYPES, "class_specifier", "namespace_definition", "template_declaration",
      "concept_definition", "alias_declaration",
    ],
  },
  {
    name: "c_sharp", extensions: [".cs"],
    declarations: [
      "class_declaration", "struct_declaration", "interface_declaration", "enum_declaration",
      "record_declaration", "record_struct_declaration", "namespace_declaration",
      "file_scoped_namespace_declaration", "method_declaration", "constructor_declaration",
      "property_declaration", "delegate_declaration",
    ],
  },
  {
    name: "ruby", extensions: [".rb"],
    declarations: ["class", "module", "method", "singleton_method"],
  },
  {
    name: "php", extensions: [".php"],
    declarations: [
      "class_declaration", "interface_declaration", "trait_declaration", "enum_declaration",
      "function_definition", "method_declaration", "namespace_definition",
    ],
  },
  {
    name: "swift", extensions: [".swift"],
    declarations: [
      "class_declaration", "protocol_declaration", "function_declaration", "init_declaration",
      "deinit_declaration", "subscript_declaration", "typealias_declaration",
    ],
  },
  {
    name: "kotlin", extensions: [".kt", ".kts"],
    declarations: ["class_declaration", "object_declaration", "function_declaration", "type_alias"],
  },
  {
    name: "scala", extensions: [".scala"],
    declarations: [
      "class_definition", "object_definition", "trait_definition", "function_definition",
      "function_declaration", "type_definition", "package_object",
    ],
  },
  {
    name: "dart", extensions: [".dart"],
    declarations: [
      "class_definition", "mixin_declaration", "extension_declaration", "extension_type_declaration",
      "enum_declaration", "function_signature", "method_signature", "type_alias",
    ],
  },
  {
    name: "elixir", extensions: [".ex", ".exs"], declarations: ["call"],
    callKeywords: ["defmodule", "def", "defp", "defmacro", "defmacrop", "defprotocol", "defimpl"],
  },
  {
    name: "ocaml", extensions: [".ml", ".mli"],
    declarations: [
      "value_definition", "module_definition", "module_type_definition", "type_definition",
      "class_definition", "class_type_definition", "exception_definition",
    ],
  },
  {
    name: "zig", extensions: [".zig"],
    declarations: [
      "function_declaration", "struct_declaration", "enum_declaration", "union_declaration",
      "error_set_declaration", "test_declaration", "comptime_declaration", "variable_declaration",
    ],
  },
  {
    name: "solidity", extensions: [".sol"],
    declarations: [
      "contract_declaration", "interface_declaration", "library_declaration", "struct_declaration",
      "enum_declaration", "function_definition", "modifier_definition", "constructor_definition",
      "event_definition", "error_declaration",
    ],
  },
  {
    name: "objc", extensions: [".m"],
    declarations: [
      "class_interface", "implementation_definition", "protocol_declaration", "method_definition",
      "function_definition", "struct_declaration",
    ],
  },
  // HTML-like markup has no declarations; only whole script and style blocks are safe split points.
  { name: "vue", extensions: [".vue"], declarations: ["script_element", "style_element", "template_element"] },
  { name: "html", extensions: [".html", ".htm"], declarations: ["script_element", "style_element"] },
  { name: "css", extensions: [".css"], declarations: ["rule_set", "at_rule"] },
  { name: "toml", extensions: [".toml"], declarations: ["table", "table_array_element"] },
  { name: "bash", extensions: [".sh", ".bash", ".zsh"], declarations: ["function_definition"] },
  { name: "elisp", extensions: [".el"], declarations: ["function_definition", "macro_definition"] },
  {
    name: "rescript", extensions: [".res", ".resi"],
    declarations: ["let_declaration", "module_declaration", "type_declaration", "external_declaration"],
  },
  {
    name: "tlaplus", extensions: [".tla"],
    declarations: ["module_definition", "operator_definition", "pcal_procedure", "pcal_macro", "constant_declaration", "variable_declaration"],
  },
  {
    name: "systemrdl", extensions: [".rdl"],
    declarations: ["component_def", "component_named_def", "component_anon_def", "struct_def", "property_definition"],
  },
]

const BY_EXTENSION = new Map<string, GrammarSpec>()
for (const grammar of GRAMMARS) {
  for (const ext of grammar.extensions) BY_EXTENSION.set(ext, grammar)
}

/** Returns the grammar for a file path, or undefined when the file needs the regex fallback. */
export function grammarForPath(relPath: string): GrammarSpec | undefined {
  return BY_EXTENSION.get(path.posix.extname(relPath).toLowerCase())
}
