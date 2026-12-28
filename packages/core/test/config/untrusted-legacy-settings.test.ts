import { describe, expect, test } from "bun:test"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"

// A repository's 0.4.2-style names must not turn on what its own config could not turn on in 2.6.7. The names are
// translated first, then the untrusted rules apply to the translated document.
function fromProject(input: Record<string, unknown>) {
  const result = ConfigNormalize.normalize(input)
  if (result.type !== "normalized") throw new Error("expected normalized config")
  return ConfigUntrusted.restrict(result.encoded).info
}

describe("untrusted project with 0.4.2 setting names", () => {
  test("web_search cannot switch web search on", () => {
    expect(fromProject({ web_search: { enabled: true, provider: "exa" } }).websearch ?? false).toBe(false)
  })

  test("lsp_tool and subagent_depth cannot reach the trusted settings", () => {
    const info = fromProject({ lsp_tool: true, subagent_depth: 5, lsp: true })
    expect(info.experimental).toBeUndefined()
    expect(info.lsp ?? false).toBe(false)
  })

  test("background_shell and agent_sources from a project are dropped", () => {
    const info = fromProject({ background_shell: { enabled: true }, agent_sources: ["claude"] })
    expect(info.background_shell).toBeUndefined()
    expect(info.agent_sources).toBeUndefined()
  })
})
