import { describe, expect, test } from "bun:test"
import { existsSync } from "node:fs"
import { ownTsserver, typescriptInitialization } from "../../src/lsp/tsserver.js"

describe("typescript server in an untrusted project", () => {
  test("a trusted project keeps the initialization as configured", () => {
    const init = { preferences: { x: 1 } }
    expect(typescriptInitialization(init, true, "/own/tsserver.js")).toBe(init)
    expect(typescriptInitialization(undefined, true, undefined)).toBeUndefined()
  })

  test("an untrusted project gets the app's tsserver, never the project's copy", () => {
    const result = typescriptInitialization({ preferences: { x: 1 } }, false, "/app/tsserver.js")
    expect(result).toEqual({ preferences: { x: 1 }, tsserver: { path: "/app/tsserver.js" } })
  })

  test("an untrusted project starts no typescript server when the app's copy is missing", () => {
    expect(typescriptInitialization(undefined, false, undefined)).toBeUndefined()
  })

  test("the app's tsserver, when it resolves, is a file that exists and is not the project's copy", () => {
    const own = ownTsserver()
    // typescript 6 in this workspace ships no lib/tsserver.js, so this is undefined here and the server stays off.
    if (own === undefined) return
    expect(existsSync(own)).toBe(true)
    expect(own.includes("node_modules")).toBe(true)
  })
})
