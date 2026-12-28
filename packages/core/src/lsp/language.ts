// File extension to LSP language id. Servers use the id to pick their grammar, so an unknown extension is sent without one.
export const LANGUAGE_IDS: Readonly<Record<string, string>> = {
  ".ts": "typescript",
  ".tsx": "typescriptreact",
  ".mts": "typescript",
  ".cts": "typescript",
  ".js": "javascript",
  ".jsx": "javascriptreact",
  ".mjs": "javascript",
  ".cjs": "javascript",
  ".py": "python",
  ".pyi": "python",
  ".go": "go",
  ".rs": "rust",
  ".c": "c",
  ".h": "c",
  ".cc": "cpp",
  ".cpp": "cpp",
  ".cxx": "cpp",
  ".hpp": "cpp",
  ".hh": "cpp",
  ".svelte": "svelte",
  ".vue": "vue",
  ".lua": "lua",
  ".sh": "shellscript",
  ".bash": "shellscript",
  ".yaml": "yaml",
  ".yml": "yaml",
  ".json": "json",
  ".jsonc": "jsonc",
}

export function languageID(file: string) {
  const dot = file.lastIndexOf(".")
  return dot === -1 ? "" : (LANGUAGE_IDS[file.slice(dot).toLowerCase()] ?? "")
}
