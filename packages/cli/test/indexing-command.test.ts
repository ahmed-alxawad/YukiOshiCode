import { describe, expect, test } from "bun:test"
import { format } from "../src/commands/handlers/indexing"

describe("yukioshi indexing", () => {
  test("says the index is off, and how to turn it on", () => {
    const text = format({ state: "disabled", message: "Codebase indexing is off.", processedFiles: 0, totalFiles: 0 })
    expect(text).toContain("codebase index: off")
    expect(text).toContain("indexing.enabled")
  })

  test("shows the progress while the index is being built", () => {
    const text = format({ state: "indexing", message: "Scanning", processedFiles: 12, totalFiles: 40 })
    expect(text).toContain("codebase index: indexing 12/40 files")
    expect(text).toContain("Scanning")
  })

  test("reports a ready index and an error without progress", () => {
    expect(format({ state: "indexed", message: "", processedFiles: 40, totalFiles: 40 })).toContain("codebase index: ready")
    expect(format({ state: "error", message: "bad key", processedFiles: 0, totalFiles: 0 })).toContain(
      "codebase index: error",
    )
  })
})
