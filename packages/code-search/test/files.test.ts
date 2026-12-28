import { describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { GRAMMAR_NAMES, useCodeSearchFiles, wasmPath } from "../src/files"

describe("code search files", () => {
  test("lists grammar names without duplicates", () => {
    expect(new Set(GRAMMAR_NAMES).size).toBe(GRAMMAR_NAMES.length)
  })

  test("resolves grammar and runtime wasm from node_modules when nothing is supplied", () => {
    expect(existsSync(wasmPath("tree-sitter.wasm"))).toBe(true)
    expect(existsSync(wasmPath("tree-sitter-go.wasm"))).toBe(true)
  })

  test("returns supplied paths and never resolves from node_modules once files are supplied", () => {
    useCodeSearchFiles({ "tree-sitter.wasm": "/bundle/tree-sitter.wasm", "tree-sitter-go.wasm": "/bundle/go.wasm" })
    try {
      expect(wasmPath("tree-sitter.wasm")).toBe("/bundle/tree-sitter.wasm")
      expect(wasmPath("tree-sitter-go.wasm")).toBe("/bundle/go.wasm")
      expect(() => wasmPath("tree-sitter-python.wasm")).toThrow("not bundled")
    } finally {
      useCodeSearchFiles({})
    }
  })

  test("sets the LanceDB binding path when supplied", () => {
    useCodeSearchFiles({ "lancedb.node": "/bundle/lancedb.node" })
    try {
      expect((globalThis as { yukioshiLanceDBBinding?: string }).yukioshiLanceDBBinding).toBe("/bundle/lancedb.node")
    } finally {
      useCodeSearchFiles({})
      delete (globalThis as { yukioshiLanceDBBinding?: string }).yukioshiLanceDBBinding
    }
  })
})
