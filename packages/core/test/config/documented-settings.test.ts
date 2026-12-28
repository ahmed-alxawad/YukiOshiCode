import { describe, expect, test } from "bun:test"
import { Schema } from "effect"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { Info } from "@yukioshi/schema/config"

// Every top-level key that docs/configuration.md documents. A key must either reach the decoded config, or the
// normalizer must say it did not use it. A key that is dropped without a word is a failure.
const documented: Record<string, unknown> = {
  $schema: "https://example.test/schema.json",
  model: "anthropic/claude-sonnet-4-5",
  small_model: "anthropic/claude-haiku-4-5",
  instructions: ["CONTRIBUTING.md"],
  permission: { edit: "ask", bash: { "*": "ask", "npm test": "allow" } },
  mcp: {
    docs: { type: "remote", url: "https://example.com/mcp" },
    files: { type: "local", command: ["npx", "-y", "@example/mcp-files"] },
  },
  memory: { enabled: true },
  sandbox: { enabled: true },
  budget: { daily: 10, monthly: 100, tokens: { session: 500000 } },
  webhooks: [{ url: "https://example.test/yukioshi", events: ["turn.finished", "turn.failed"], secret: "s" }],
  triggers: { enabled: true, token_env: "YUKIOSHI_TRIGGER_TOKEN", directories: ["/home/user/repo"], mode: "review" },
  autoupdate: "notify",
  provider: {},
  enabled_providers: ["anthropic"],
  disabled_providers: ["openai"],
  shell: "/bin/bash",
  redact: { enabled: true },
  hooks: {},
  skills: { paths: ["skills"] },
  indexing: { enabled: false },
  code_graph: { enabled: false },
  lsp: false,
  lsp_tool: false,
  formatter: false,
  web_search: { enabled: false, provider: "exa" },
  learning: { nudges: false },
  repo_map: { enabled: false },
  webfetch: { allow_private: false },
  compaction: {},
  goal: { enabled: true, max_rounds: 20 },
  loop: { enabled: true, max_runs: 50, min_interval: 60 },
  fallback: {},
  tool_limits: { repeat_nudge: true },
  tool_search: { enabled: "auto" },
  delegate: { enabled: false },
  browser: { enabled: false },
  checkpoints: { enabled: false },
  git: { auto_commit: false },
  audit: { enabled: false },
  subagents: { background: false, parallel: false, fork: false },
  background_shell: { enabled: false },
  share: "manual",
  enterprise: {},
  default_agent: "build",
  architect: { enabled: false },
  agent_sources: [],
  subagent_depth: 1,
  snapshot: true,
  steer: false,
  agent: { reviewer: { description: "reviews changes" } },
}

// Documented names whose setting is stored under another key of the normalized config.
const renamed: Record<string, string> = {
  autoupdate: "update",
  snapshot: "snapshots",
  small_model: "agents",
  agent: "agents",
  permission: "permissions",
  provider: "providers",
  enabled_providers: "policies",
  disabled_providers: "policies",
  web_search: "websearch",
  subagent_depth: "experimental",
  lsp_tool: "experimental",
}

function normalized(input: unknown) {
  const result = ConfigNormalize.normalize(input)
  expect(result.type).toBe("normalized")
  if (result.type !== "normalized") throw new Error("expected normalized config")
  return result
}

// Documented keys that this version does not use at all. Empty: every key a 0.4.2 file documents either reaches the
// normalized document or is named here with the reason. A key that is only reported as unsupported fails the test,
// because the program would start and the user's setting would do nothing.
const droppedOnPurpose: Record<string, string> = {}

describe("documented settings of a 0.4.2 config", () => {
  test("every documented key is used or translated, and none is only reported", () => {
    const result = normalized(documented)
    const silent: string[] = []
    for (const key of Object.keys(documented)) {
      if (key === "$schema" || key in droppedOnPurpose) continue
      const target = renamed[key] ?? key
      if (!(target in result.encoded)) silent.push(key)
    }
    expect(silent).toEqual([])
    const reportedAsUnsupported = result.diagnostics
      .filter((item) => item.kind === "unsupported" && Object.hasOwn(documented, item.path[0]!))
      .map((item) => item.path[0])
    expect(reportedAsUnsupported).toEqual([])
  })

  test("0.4.2 web_search, subagent_depth and lsp_tool reach their new settings", () => {
    expect(normalized({ web_search: { enabled: true, provider: "parallel" } }).encoded.websearch).toEqual({
      provider: "parallel",
    })
    expect(normalized({ web_search: { enabled: true } }).encoded.websearch).toEqual({ provider: "exa" })
    expect(normalized({ web_search: { provider: "parallel" } }).encoded.websearch).toBe(false)
    expect(normalized({ web_search: { enabled: false } }).encoded.websearch).toBe(false)

    const translated = normalized({ subagent_depth: 3, lsp_tool: true })
    expect(translated.encoded.experimental).toMatchObject({ subagent_depth: 3, lsp_tool: true })
    expect(translated.diagnostics.filter((item) => item.kind === "unsupported")).toEqual([])
  })

  test("a new setting written beside its 0.4.2 name wins, and the conflict is reported", () => {
    const search = normalized({ web_search: { enabled: true }, websearch: { provider: "random" } })
    expect(search.encoded.websearch).toEqual({ provider: "random" })
    expect(search.diagnostics.some((item) => item.kind === "conflict" && item.path[0] === "websearch")).toBe(true)

    const depth = normalized({ subagent_depth: 3, experimental: { subagent_depth: 2 } })
    expect(depth.encoded.experimental).toMatchObject({ subagent_depth: 2 })
    expect(depth.diagnostics.some((item) => item.kind === "conflict")).toBe(true)
  })

  test("a malformed 0.4.2 value is skipped with a diagnostic, not a crash", () => {
    const result = normalized({ subagent_depth: -1, web_search: "exa" })
    expect(result.encoded.experimental).toBeUndefined()
    expect(result.encoded.websearch).toBeUndefined()
    const invalid = result.diagnostics.filter((item) => item.kind === "invalid").map((item) => item.path[0])
    expect(invalid.sort()).toEqual(["subagent_depth", "web_search"])
  })

  test("the normalized document still decodes and starts", () => {
    const result = normalized(documented)
    expect(() => Schema.decodeUnknownSync(Info, { errors: "all", onExcessProperty: "ignore" })(result.encoded)).not.toThrow()
  })

  test("an unknown top-level key is reported, not dropped silently", () => {
    const result = normalized({ model: "anthropic/claude-sonnet-4-5", made_up_setting: true })
    expect(result.diagnostics.some((item) => item.path[0] === "made_up_setting")).toBe(true)
  })

  test("the values reach the normalized document", () => {
    const result = normalized(documented)
    expect(result.encoded.model).toMatchObject({ providerID: "anthropic", model: "claude-sonnet-4-5" })
    expect(result.encoded.permissions).toBeArray()
    expect(result.encoded.update).toBe("notify")
  })
})
