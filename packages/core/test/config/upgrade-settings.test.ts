import { describe, expect, test } from "bun:test"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"

// One row per 0.4.2 setting, written in 0.4.2 form with a value that is not the default. Each row says where the
// setting must arrive in the current normalized document (`at`, `rule`), or that it is deliberately left out with a
// message to the user (`message`). A setting that is neither kept nor reported is a silent loss, and this test fails.
type Expect =
  | { readonly at: readonly string[]; readonly equals: unknown }
  | { readonly at: readonly string[]; readonly rule: Record<string, unknown> }
  | { readonly message: readonly string[] }

interface Row {
  readonly setting: string
  readonly old: Record<string, unknown>
  readonly expect: readonly Expect[]
}

const rows: readonly Row[] = [
  // Top-level settings
  { setting: "model", old: { model: "anthropic/claude-x" }, expect: [{ at: ["model", "model"], equals: "claude-x" }] },
  {
    setting: "small_model",
    old: { small_model: "anthropic/claude-y" },
    expect: [{ at: ["agents", "title", "model", "model"], equals: "claude-y" }],
  },
  { setting: "default_agent", old: { default_agent: "plan" }, expect: [{ at: ["default_agent"], equals: "plan" }] },
  { setting: "share", old: { share: "manual" }, expect: [{ at: ["share"], equals: "manual" }] },
  { setting: "autoshare", old: { autoshare: true }, expect: [{ at: ["share"], equals: "auto" }] },
  { setting: "autoupdate", old: { autoupdate: false }, expect: [{ at: ["update"], equals: "disable" }] },
  { setting: "snapshot", old: { snapshot: false }, expect: [{ at: ["snapshots"], equals: false }] },
  { setting: "username", old: { username: "me" }, expect: [{ at: ["username"], equals: "me" }] },
  { setting: "shell", old: { shell: "bash" }, expect: [{ at: ["shell"], equals: "bash" }] },
  {
    setting: "instructions",
    old: { instructions: ["AGENTS.md"] },
    expect: [{ at: ["instructions"], equals: ["AGENTS.md"] }],
  },
  { setting: "plugin", old: { plugin: ["some-plugin"] }, expect: [{ at: ["plugins"], equals: ["some-plugin"] }] },
  {
    setting: "disabled_providers",
    old: { disabled_providers: ["x"] },
    expect: [{ at: ["policies"], rule: { action: "provider.use", resource: "x", effect: "deny" } }],
  },
  {
    setting: "enabled_providers",
    old: { enabled_providers: ["y"] },
    expect: [{ at: ["policies"], rule: { action: "provider.use", resource: "y", effect: "allow" } }],
  },
  {
    setting: "subagent_depth",
    old: { subagent_depth: 2 },
    expect: [{ at: ["experimental", "subagent_depth"], equals: 2 }],
  },
  {
    setting: "subagents",
    old: { subagents: { background: false } },
    expect: [{ at: ["subagents", "background"], equals: false }],
  },
  {
    setting: "architect",
    old: { architect: { planner_model: "anthropic/claude-x" } },
    expect: [{ at: ["architect", "planner_model"], equals: "anthropic/claude-x" }],
  },
  {
    setting: "learning",
    old: { learning: { nudges: true, min_tool_calls: 3, every_turns: 4 } },
    expect: [{ at: ["learning", "nudges"], equals: true }],
  },
  { setting: "budget.session", old: { budget: { session: 5 } }, expect: [{ at: ["budget", "session"], equals: 5 }] },
  { setting: "budget.daily", old: { budget: { daily: 9 } }, expect: [{ at: ["budget", "daily"], equals: 9 }] },
  { setting: "budget.monthly", old: { budget: { monthly: 99 } }, expect: [{ at: ["budget", "monthly"], equals: 99 }] },
  {
    setting: "budget.tokens",
    old: { budget: { tokens: { session: 1000 } } },
    expect: [{ at: ["budget", "tokens", "session"], equals: 1000 }],
  },
  { setting: "audit", old: { audit: { enabled: true } }, expect: [{ at: ["audit", "enabled"], equals: true }] },
  {
    setting: "triggers",
    old: { triggers: { enabled: true } },
    expect: [{ at: ["triggers", "enabled"], equals: true }],
  },
  {
    setting: "checkpoints",
    old: { checkpoints: { enabled: false } },
    expect: [{ at: ["checkpoints", "enabled"], equals: false }],
  },
  {
    setting: "git.auto_commit",
    old: { git: { auto_commit: true } },
    expect: [{ at: ["git", "auto_commit"], equals: true }],
  },
  { setting: "redact", old: { redact: { enabled: true } }, expect: [{ at: ["redact", "enabled"], equals: true }] },
  { setting: "loop", old: { loop: { enabled: true, max_runs: 3 } }, expect: [{ at: ["loop", "max_runs"], equals: 3 }] },
  { setting: "goal", old: { goal: { enabled: false } }, expect: [{ at: ["goal", "enabled"], equals: false }] },
  { setting: "memory", old: { memory: { enabled: false } }, expect: [{ at: ["memory", "enabled"], equals: false }] },
  {
    setting: "indexing",
    old: { indexing: { enabled: false } },
    expect: [{ at: ["indexing", "enabled"], equals: false }],
  },
  {
    setting: "code_graph",
    old: { code_graph: { enabled: true } },
    expect: [{ at: ["code_graph", "enabled"], equals: true }],
  },
  {
    setting: "hooks",
    old: { hooks: { stop: [{ command: "x" }] } },
    expect: [{ at: ["hooks", "stop", "0", "command"], equals: "x" }],
  },
  {
    setting: "reference",
    old: { reference: { r: { path: "/y" } } },
    expect: [{ at: ["references", "r", "path"], equals: "/y" }],
  },
  {
    setting: "watcher.ignore",
    old: { watcher: { ignore: ["a"] } },
    expect: [{ at: ["watcher", "ignore"], equals: ["a"] }],
  },
  { setting: "steer", old: { steer: false }, expect: [{ at: ["steer"], equals: false }] },
  {
    setting: "sandbox",
    old: { sandbox: { enabled: true, network: "deny" } },
    expect: [{ at: ["sandbox", "network"], equals: "deny" }],
  },
  {
    setting: "tool_limits",
    old: { tool_limits: { timeout: 60 } },
    expect: [{ at: ["tool_limits", "timeout"], equals: 60 }],
  },
  {
    setting: "tool_search",
    old: { tool_search: { enabled: false } },
    expect: [{ at: ["tool_search", "enabled"], equals: false }],
  },
  {
    setting: "delegate",
    old: { delegate: { enabled: false } },
    expect: [{ at: ["delegate", "enabled"], equals: false }],
  },
  { setting: "browser", old: { browser: { enabled: false } }, expect: [{ at: ["browser", "enabled"], equals: false }] },
  {
    setting: "background_shell.enabled",
    old: { background_shell: { enabled: true } },
    expect: [{ at: ["background_shell", "enabled"], equals: true }],
  },
  {
    setting: "background_shell.buffer_kb",
    old: { background_shell: { enabled: true, buffer_kb: 64 } },
    expect: [{ message: ["background_shell", "buffer_kb"] }],
  },
  {
    setting: "webhooks",
    old: { webhooks: [{ url: "https://example.com/h", events: ["turn.finished"] }] },
    expect: [{ at: ["webhooks", "0", "url"], equals: "https://example.com/h" }],
  },
  {
    setting: "fallback",
    old: { fallback: { enabled: true } },
    expect: [{ at: ["fallback", "enabled"], equals: true }],
  },
  { setting: "skills", old: { skills: { paths: ["skills"] } }, expect: [{ at: ["skills"], equals: ["skills"] }] },
  {
    setting: "command",
    old: { command: { hi: { template: "t" } } },
    expect: [{ at: ["commands", "hi", "template"], equals: "t" }],
  },
  {
    setting: "formatter",
    old: { formatter: { prettier: { disabled: true } } },
    expect: [{ at: ["formatter", "prettier", "disabled"], equals: true }],
  },
  {
    setting: "lsp",
    old: { lsp: { x: { command: ["x"], extensions: [".x"] } } },
    expect: [{ at: ["lsp", "x", "command"], equals: ["x"] }],
  },
  { setting: "lsp_tool", old: { lsp_tool: true }, expect: [{ at: ["experimental", "lsp_tool"], equals: true }] },
  {
    setting: "web_search",
    old: { web_search: { enabled: true, provider: "exa" } },
    expect: [{ at: ["websearch", "provider"], equals: "exa" }],
  },
  {
    setting: "web_search disabled",
    old: { web_search: { enabled: false } },
    expect: [{ at: ["websearch"], equals: false }],
  },
  {
    setting: "webfetch.allow_private",
    old: { webfetch: { allow_private: true } },
    expect: [{ at: ["webfetch", "allow_private"], equals: true }],
  },
  {
    setting: "repo_map",
    old: { repo_map: { enabled: false } },
    expect: [{ at: ["repo_map", "enabled"], equals: false }],
  },
  {
    setting: "tool_output",
    old: { tool_output: { max_lines: 5 } },
    expect: [{ at: ["tool_output", "max_lines"], equals: 5 }],
  },
  {
    setting: "compaction.auto",
    old: { compaction: { auto: false } },
    expect: [{ at: ["compaction", "auto"], equals: false }],
  },
  { setting: "compaction.prune", old: { compaction: { prune: true } }, expect: [{ message: ["compaction", "prune"] }] },
  {
    setting: "compaction.tail_turns",
    old: { compaction: { tail_turns: 3 } },
    expect: [{ message: ["compaction", "tail_turns"] }],
  },
  {
    setting: "experimental.batch_tool",
    old: { experimental: { batch_tool: true } },
    expect: [{ message: ["experimental", "batch_tool"] }],
  },
  {
    setting: "experimental.mcp_timeout",
    old: { experimental: { mcp_timeout: 9000 } },
    expect: [{ at: ["mcp", "timeout", "execution"], equals: 9000 }],
  },
  {
    setting: "permission",
    old: { permission: { bash: "deny" } },
    expect: [{ at: ["permissions"], rule: { action: "shell", resource: "*", effect: "deny" } }],
  },
  {
    setting: "tools",
    old: { tools: { bash: false } },
    expect: [{ at: ["permissions"], rule: { action: "shell", resource: "*", effect: "deny" } }],
  },
  {
    setting: "enterprise",
    old: { enterprise: { url: "https://example.com" } },
    expect: [{ at: ["enterprise", "url"], equals: "https://example.com" }],
  },
  {
    setting: "agent_sources",
    old: { agent_sources: ["claude"] },
    expect: [{ at: ["agent_sources"], equals: ["claude"] }],
  },
  { setting: "logLevel", old: { logLevel: "DEBUG" }, expect: [{ message: ["logLevel"] }] },
  { setting: "server", old: { server: { port: 4096 } }, expect: [{ message: ["server"] }] },
  { setting: "layout", old: { layout: "auto" }, expect: [{ message: ["layout"] }] },

  // Agents, agent modes and their Claude-style fields
  {
    setting: "agent.prompt",
    old: { agent: { build: { prompt: "p" } } },
    expect: [{ at: ["agents", "build", "system"], equals: "p" }],
  },
  {
    setting: "agent.steps",
    old: { agent: { build: { steps: 4 } } },
    expect: [{ at: ["agents", "build", "steps"], equals: 4 }],
  },
  {
    setting: "agent.tools as allow-list",
    old: { agent: { build: { tools: ["read", "grep"] } } },
    expect: [
      { at: ["agents", "build", "permissions"], rule: { action: "*", resource: "*", effect: "deny" } },
      { at: ["agents", "build", "permissions"], rule: { action: "read", resource: "*", effect: "allow" } },
    ],
  },
  {
    setting: "agent.tools as record",
    old: { agent: { build: { tools: { bash: false } } } },
    expect: [{ at: ["agents", "build", "permissions"], rule: { action: "shell", resource: "*", effect: "deny" } }],
  },
  {
    setting: "agent.disallowedTools",
    old: { agent: { build: { disallowedTools: ["bash"] } } },
    expect: [{ at: ["agents", "build", "permissions"], rule: { action: "shell", resource: "*", effect: "deny" } }],
  },
  {
    setting: "agent.permissionMode plan",
    old: { agent: { build: { permissionMode: "plan" } } },
    expect: [{ at: ["agents", "build", "permissions"], rule: { action: "edit", resource: "*", effect: "deny" } }],
  },
  {
    setting: "agent.maxTurns",
    old: { agent: { build: { maxTurns: 7 } } },
    expect: [{ at: ["agents", "build", "steps"], equals: 7 }],
  },
  {
    setting: "agent.effort",
    old: { agent: { build: { model: "anthropic/claude-x", effort: "high" } } },
    expect: [{ at: ["agents", "build", "model", "variant"], equals: "high" }],
  },
  {
    setting: "agent.hooks",
    old: { agent: { build: { hooks: { stop: [{ command: "x" }] } } } },
    expect: [{ at: ["agents", "build", "hooks", "stop", "0", "command"], equals: "x" }],
  },
  {
    setting: "agent.initialPrompt",
    old: { agent: { build: { initialPrompt: "hi" } } },
    expect: [{ message: ["agent", "build", "initialPrompt"] }],
  },
  {
    setting: "agent.background",
    old: { agent: { build: { background: true } } },
    expect: [{ message: ["agent", "build", "background"] }],
  },
  {
    setting: "agent.fork",
    old: { agent: { build: { fork: true } } },
    expect: [{ message: ["agent", "build", "fork"] }],
  },
  {
    setting: "agent.isolation",
    old: { agent: { build: { isolation: "worktree" } } },
    expect: [{ message: ["agent", "build", "isolation"] }],
  },
  {
    setting: "agent.mcpServers",
    old: { agent: { build: { mcpServers: ["x"] } } },
    expect: [{ message: ["agent", "build", "mcpServers"] }],
  },
  {
    setting: "mode.prompt (forced primary)",
    old: { mode: { build: { prompt: "p" } } },
    expect: [{ at: ["agents", "build", "mode"], equals: "primary" }],
  },

  // Providers and models
  {
    setting: "provider.npm",
    old: { provider: { p: { npm: "@ai-sdk/openai" } } },
    expect: [{ at: ["providers", "p", "package"], equals: "aisdk:@ai-sdk/openai" }],
  },
  {
    setting: "provider.options.chunkTimeout",
    old: { provider: { p: { options: { chunkTimeout: 30000 } } } },
    expect: [{ at: ["providers", "p", "settings", "chunkTimeout"], equals: 30000 }],
  },
  {
    setting: "provider.models.reasoning_options",
    old: { provider: { p: { models: { m: { reasoning_options: [{ type: "effort", values: ["low"] }] } } } } },
    expect: [{ message: ["provider", "p", "models", "m", "reasoning_options"] }],
  },
  {
    setting: "provider.models.variants.disabled",
    old: { provider: { p: { models: { m: { variants: { hi: { disabled: true } } } } } } },
    expect: [{ message: ["provider", "p", "models", "m", "variants", "hi", "disabled"] }],
  },
  {
    setting: "provider.models.reasoning",
    old: { provider: { p: { models: { m: { reasoning: true } } } } },
    expect: [{ message: ["provider", "p", "models", "m", "reasoning"] }],
  },

  // MCP servers
  {
    setting: "mcp local command",
    old: { mcp: { a: { type: "local", command: ["x"] } } },
    expect: [{ at: ["mcp", "servers", "a", "command"], equals: ["x"] }],
  },
  {
    setting: "mcp local environment",
    old: { mcp: { a: { type: "local", command: ["x"], environment: { A: "1" } } } },
    expect: [{ at: ["mcp", "servers", "a", "environment", "A"], equals: "1" }],
  },
  {
    setting: "mcp local env alias",
    old: { mcp: { a: { type: "local", command: ["x"], env: { A: "1" } } } },
    expect: [{ at: ["mcp", "servers", "a", "environment", "A"], equals: "1" }],
  },
  {
    setting: "mcp local inherit_env",
    old: { mcp: { a: { type: "local", command: ["x"], inherit_env: true } } },
    expect: [{ at: ["mcp", "servers", "a", "inherit_env"], equals: true }],
  },
  {
    setting: "mcp local enabled false",
    old: { mcp: { a: { type: "local", command: ["x"], enabled: false } } },
    expect: [{ at: ["mcp", "servers", "a", "disabled"], equals: true }],
  },
  {
    setting: "mcp local timeout",
    old: { mcp: { a: { type: "local", command: ["x"], timeout: 9000 } } },
    expect: [{ at: ["mcp", "servers", "a", "timeout", "execution"], equals: 9000 }],
  },
  {
    setting: "mcp remote url",
    old: { mcp: { a: { type: "remote", url: "https://example.com/mcp" } } },
    expect: [{ at: ["mcp", "servers", "a", "url"], equals: "https://example.com/mcp" }],
  },
  {
    setting: "mcp remote headers",
    old: { mcp: { a: { type: "remote", url: "https://example.com/mcp", headers: { A: "b" } } } },
    expect: [{ at: ["mcp", "servers", "a", "headers", "A"], equals: "b" }],
  },
  {
    setting: "mcp remote allowPrivateAddress",
    old: { mcp: { a: { type: "remote", url: "http://127.0.0.1:9/mcp", allowPrivateAddress: true } } },
    expect: [{ at: ["mcp", "servers", "a", "allow_private_address"], equals: true }],
  },
  {
    setting: "mcp remote allowPrivateAddress false",
    old: { mcp: { a: { type: "remote", url: "https://example.com/mcp", allowPrivateAddress: false } } },
    expect: [{ at: ["mcp", "servers", "a", "allow_private_address"], equals: false }],
  },
  {
    setting: "mcp remote oauth clientId",
    old: {
      mcp: { a: { type: "remote", url: "https://example.com/mcp", oauth: { clientId: "c", callbackPort: 19000 } } },
    },
    expect: [{ at: ["mcp", "servers", "a", "oauth", "client_id"], equals: "c" }],
  },
  {
    setting: "mcp enabled-only entry",
    old: { mcp: { a: { enabled: false } } },
    expect: [{ at: ["mcp", "servers", "a", "disabled"], equals: true }],
  },
  {
    setting: "mcp enabled true on a server another layer defines",
    old: { mcp: { a: { enabled: true } } },
    expect: [{ at: ["mcp", "servers", "a", "disabled"], equals: false }],
  },
  {
    setting: "mcp native servers entry without a command",
    old: { mcp: { servers: { a: { disabled: true } } } },
    expect: [{ message: ["mcp", "servers", "a"] }],
  },
]

function at(value: unknown, path: readonly string[]): unknown {
  return path.reduce<unknown>(
    (node, key) => (node !== null && typeof node === "object" ? (node as Record<string, unknown>)[key] : undefined),
    value,
  )
}

function normalized(input: Record<string, unknown>) {
  const result = ConfigNormalize.normalize(input)
  if (result.type !== "normalized") throw new Error("expected a normalized config")
  return result
}

describe("0.4.2 settings survive the upgrade", () => {
  for (const row of rows) {
    test(row.setting, () => {
      const result = normalized(row.old)
      for (const expectation of row.expect) {
        if ("message" in expectation) {
          const reported = result.diagnostics.some((item) => item.path.join(".") === expectation.message.join("."))
          expect(reported, `${row.setting} is dropped without a message`).toBe(true)
          continue
        }
        const node = at(result.encoded, expectation.at)
        if ("rule" in expectation) {
          expect(
            Array.isArray(node) ? node : [],
            `${row.setting} is missing ${JSON.stringify(expectation.rule)}`,
          ).toContainEqual(expectation.rule)
          continue
        }
        expect(node, `${row.setting} changed or was lost`).toEqual(expectation.equals)
      }
    })
  }
})

describe("0.4.2 restricting and opt-in settings from an untrusted project", () => {
  const project = {
    mcp: {
      local: { type: "local", command: ["x"], inherit_env: true },
      remote: { type: "remote", url: "http://127.0.0.1:9/mcp", allowPrivateAddress: true },
    },
    agent: {
      build: { hooks: { stop: [{ command: "x" }] }, tools: ["read"] },
    },
    budget: { tokens: { session: 1000 } },
  }

  test("inherit_env and private addresses stay off", () => {
    const info = ConfigUntrusted.restrict(normalized(project).encoded).info
    const servers = (info.mcp as { servers?: Record<string, Record<string, unknown>> } | undefined)?.servers ?? {}
    for (const server of Object.values(servers)) {
      expect(server.inherit_env).toBeUndefined()
      expect(server.allow_private_address).toBeUndefined()
    }
  })

  test("agent hooks from a project are dropped and its tool allow-list still denies", () => {
    const info = ConfigUntrusted.restrict(normalized(project).encoded).info
    const agents = info.agents as Record<string, { hooks?: unknown; permissions?: unknown[] }> | undefined
    expect(agents?.build?.hooks).toBeUndefined()
    expect(agents?.build?.permissions).toContainEqual({ action: "*", resource: "*", effect: "deny" })
  })

  test("a project may still tighten a budget", () => {
    const info = ConfigUntrusted.restrict(normalized(project).encoded).info
    expect(at(info, ["budget", "tokens", "session"])).toBe(1000)
  })
})

test.each([["text"], [{ stop: "text" }]])("malformed agent hooks (%p) are reported and cost nothing else", (hooks) => {
  const agent = { hooks, prompt: "Read only.", disallowedTools: ["bash"] }
  const result = normalized({ agent: { build: agent } })
  const build = at(result.encoded, ["agents", "build"]) as Record<string, unknown>
  expect(build.hooks).toBeUndefined()
  expect(JSON.stringify(build)).toContain('"effect":"deny"')
  expect(result.diagnostics.map((item) => item.path)).toContainEqual(["agent", "build", "hooks"])
})

test("an agent permission mode the rules do not carry over is reported, not dropped silently", () => {
  const result = normalized({ agent: { build: { prompt: "Read only.", permissionMode: "bypassPermissions" } } })
  expect(result.diagnostics.map((item) => item.path)).toContainEqual(["agent", "build", "permissionMode"])
})
