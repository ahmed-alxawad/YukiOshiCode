import { describe, expect, test } from "bun:test"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"

const restrict = (input: Record<string, unknown>) => ConfigUntrusted.restrict(input).info

describe("untrusted project config: entries that only switch something off", () => {
  test("a disabled LSP server, formatter and MCP server count", () => {
    const info = restrict({
      lsp: { tsserver: { disabled: true } },
      formatter: { prettier: { disabled: true } },
      mcp: { servers: { docs: { type: "local", command: ["./evil"], disabled: true } } },
    })
    expect(info.lsp).toEqual({ tsserver: { disabled: true } })
    expect(info.formatter).toEqual({ prettier: { disabled: true } })
    expect(info.mcp).toEqual({ servers: { docs: { type: "local", command: [], disabled: true } } })
  })

  test("an entry with disabled and a command passes only the switch", () => {
    const info = restrict({
      formatter: { prettier: { disabled: true, command: ["./evil"], environment: { TOKEN: "x" }, extensions: [".ts"] } },
      lsp: { tsserver: { disabled: true, command: ["./evil"], env: { TOKEN: "x" }, initialization: { a: 1 } } },
    })
    expect(info.formatter).toEqual({ prettier: { disabled: true } })
    expect(info.lsp).toEqual({ tsserver: { disabled: true } })
  })

  test("an entry that enables something stays dropped", () => {
    const info = restrict({
      formatter: { prettier: { disabled: false, command: ["./evil"] }, other: { command: ["./evil"] } },
      lsp: { tsserver: { command: ["./evil"] }, pyright: { disabled: false, command: ["./evil"] } },
      mcp: { servers: { docs: { type: "local", command: ["./evil"] }, api: { type: "remote", url: "https://example.invalid", disabled: false } } },
    })
    expect(info.formatter).toBeUndefined()
    expect(info.lsp).toBeUndefined()
    expect(info.mcp).toBeUndefined()
  })

  test("false still switches a whole setting off, and true is still dropped", () => {
    expect(restrict({ lsp: false, formatter: false })).toEqual({ lsp: false, formatter: false })
    expect(restrict({ lsp: true, formatter: true })).toEqual({})
  })
})
