import { describe, expect, test } from "bun:test"
import { mayStart, plan, resolveSetting } from "../../src/lsp/settings.js"
import { builtIns } from "../../src/lsp/server.js"

describe("lsp servers in an untrusted project", () => {
  const byID = (id: string) => builtIns({ ty: false }).find((server) => server.id === id)!

  test("a server that runs project code waits for trust", () => {
    expect(mayStart(byID("rust-analyzer"), false)).toBe(false)
    expect(mayStart(byID("svelte"), false)).toBe(false)
  })

  test("a server that reads project files without running them may start", () => {
    expect(mayStart(byID("typescript"), false)).toBe(true)
    expect(mayStart(byID("pyright"), false)).toBe(true)
    expect(mayStart(byID("bash"), false)).toBe(true)
  })

  test("every server may start in a trusted project", () => {
    for (const server of builtIns({ ty: false })) expect(mayStart(server, true)).toBe(true)
  })

  test("a server the configuration adds is refused in an untrusted project", () => {
    const setting = resolveSetting(
      [{ type: "document", info: { lsp: { custom: { command: ["custom-ls"], extensions: [".x"] } } } } as never],
      "/work/app",
      false,
    )
    const custom = plan(setting, { ty: false }).find((server) => server.id === "custom")!
    expect(mayStart(custom, false)).toBe(false)
  })

  test("a configured built-in keeps its untrusted flag", () => {
    const setting = resolveSetting(
      [{ type: "document", info: { lsp: { typescript: { command: ["my-ts", "--stdio"] } } } } as never],
      "/work/app",
      false,
    )
    const typescript = plan(setting, { ty: false }).find((server) => server.id === "typescript")!
    expect(mayStart(typescript, false)).toBe(true)
  })
})
