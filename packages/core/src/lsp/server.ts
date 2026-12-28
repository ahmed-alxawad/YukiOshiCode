// Built-in language servers. A server runs when its program is on PATH or in the app's bin folder; when it is not, a
// trusted project may download it (lsp/install.ts). A configured `lsp` entry with the same id replaces the command,
// extensions or environment here.
import path from "node:path"
import { existsSync, statSync } from "node:fs"

export interface Info {
  readonly id: string
  readonly extensions: readonly string[]
  /** The program and its arguments. The first item is looked up on PATH. */
  readonly command: readonly string[]
  /** File or folder names that mark a project root. Searched upward from the file, never above the project. */
  readonly markers: readonly string[]
  readonly env?: Readonly<Record<string, string>>
  readonly initialization?: Readonly<Record<string, unknown>>
  /**
   * The server only reads project files and does not run project code, so it may start in an untrusted project.
   * Servers without this flag (rust-analyzer, svelte, custom ones) run the project's build scripts or packages.
   */
  readonly untrusted?: boolean
}

export const TypeScript: Info = {
  id: "typescript",
  untrusted: true,
  extensions: [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"],
  command: ["typescript-language-server", "--stdio"],
  markers: ["tsconfig.json", "jsconfig.json", "package.json"],
}

export const Pyright: Info = {
  id: "pyright",
  untrusted: true,
  extensions: [".py", ".pyi"],
  command: ["pyright-langserver", "--stdio"],
  markers: ["pyproject.toml", "setup.py", "setup.cfg", "requirements.txt", "Pipfile", "pyrightconfig.json"],
}

export const Ty: Info = {
  id: "ty",
  untrusted: true,
  extensions: [".py", ".pyi"],
  command: ["ty", "server"],
  markers: ["pyproject.toml", "setup.py", "setup.cfg", "requirements.txt", "Pipfile"],
}

export const Gopls: Info = {
  id: "gopls",
  untrusted: true,
  extensions: [".go"],
  command: ["gopls"],
  markers: ["go.work", "go.mod"],
}

export const RustAnalyzer: Info = {
  id: "rust-analyzer",
  extensions: [".rs"],
  command: ["rust-analyzer"],
  markers: ["Cargo.toml"],
}

export const Clangd: Info = {
  id: "clangd",
  untrusted: true,
  extensions: [".c", ".h", ".cc", ".cpp", ".cxx", ".hpp", ".hh"],
  command: ["clangd"],
  markers: ["compile_commands.json", "compile_flags.txt", ".clangd", "CMakeLists.txt", "Makefile"],
}

export const Svelte: Info = {
  id: "svelte",
  extensions: [".svelte"],
  command: ["svelteserver", "--stdio"],
  markers: ["package.json"],
}

export const Lua: Info = {
  id: "lua",
  untrusted: true,
  extensions: [".lua"],
  command: ["lua-language-server"],
  markers: [".luarc.json", ".luarc.jsonc"],
}

export const Bash: Info = {
  id: "bash",
  untrusted: true,
  extensions: [".sh", ".bash"],
  command: ["bash-language-server", "start"],
  markers: [],
}

export const Yaml: Info = {
  id: "yaml",
  untrusted: true,
  extensions: [".yaml", ".yml"],
  command: ["yaml-language-server", "--stdio"],
  markers: [],
}

/** Built-in servers in priority order. `ty` replaces `pyright` only when the experimental flag is on. */
export function builtIns(options: { readonly ty: boolean }): Info[] {
  return [TypeScript, options.ty ? Ty : Pyright, Gopls, RustAnalyzer, Clangd, Svelte, Lua, Bash, Yaml]
}

/** The nearest folder from `file` upward that holds a marker, never above `project`. Falls back to `project`. */
export function findRoot(file: string, markers: readonly string[], project: string): string {
  if (markers.length === 0) return project
  const stop = path.resolve(project)
  let dir = path.dirname(path.resolve(file))
  while (dir.startsWith(stop)) {
    if (markers.some((marker) => existsSync(path.join(dir, marker)))) return dir
    if (dir === stop) break
    const parent = path.dirname(dir)
    if (parent === dir) break
    dir = parent
  }
  return stop
}

export { isInside } from "../project/program.js"

export function isFile(file: string) {
  try {
    return statSync(file).isFile()
  } catch {
    return false
  }
}
