import { createRequire } from "node:module"
import { GRAMMARS } from "./grammars"

/** Every tree-sitter grammar file name this package may load, without the prefix or suffix. */
export const GRAMMAR_NAMES: string[] = GRAMMARS.map((grammar) => grammar.name)

/**
 * Paths of wasm and native files supplied by a bundler. Set once at startup; a built
 * program has no node_modules, so the supplied map is the only source once it is set.
 */
let suppliedFiles: Map<string, string> | undefined

/** Maps file names such as "tree-sitter-go.wasm" to absolute paths. */
export function useCodeSearchFiles(files: Record<string, string>): void {
  // An empty map means "nothing supplied", so development resolution stays on.
  suppliedFiles = Object.keys(files).length > 0 ? new Map(Object.entries(files)) : undefined
  const lanceDbBinding = files["lancedb.node"]
  if (lanceDbBinding !== undefined) {
    (globalThis as { yukioshiLanceDBBinding?: string }).yukioshiLanceDBBinding = lanceDbBinding
  }
}

/** Returns the absolute path of a bundled file, or resolves it from node_modules in development. */
export function wasmPath(fileName: string): string {
  const supplied = suppliedFiles?.get(fileName)
  if (supplied !== undefined) return supplied
  if (suppliedFiles !== undefined) throw new Error(`Code search file was not bundled: ${fileName}`)
  return resolveFromNodeModules(fileName)
}

function resolveFromNodeModules(fileName: string): string {
  const require = createRequire(import.meta.url)
  if (fileName === "tree-sitter.wasm") return require.resolve("web-tree-sitter/tree-sitter.wasm")
  return require.resolve(`tree-sitter-wasms/out/${fileName}`)
}
