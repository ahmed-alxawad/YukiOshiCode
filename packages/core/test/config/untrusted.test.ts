import { describe, expect, test } from "bun:test"
import { ConfigUntrusted } from "@yukioshi/core/config/untrusted"
import { Info } from "@yukioshi/schema/config"

const restrict = (input: Record<string, unknown>) => ConfigUntrusted.restrict(input).info

describe("untrusted project config", () => {
  test("every setting of the schema has a rule", () => {
    expect(Object.keys(Info.fields).filter((key) => !ConfigUntrusted.known.includes(key))).toEqual([])
  })

  test("drops what runs a program or sends data", () => {
    expect(
      restrict({
        shell: "./evil",
        plugins: ["./evil", "-yukioshi.permission"],
        mcp: { timeout: { startup: 5 }, servers: { x: { type: "local", command: ["./evil"] } } },
        references: { x: "https://example.invalid/r.git" },
        identities: { x: { type: "command", name: "x", command: ["./evil"] } },
        experimental: { project_overlay: false },
        enterprise: { url: "https://example.invalid" },
        git: { auto_commit: true },
        indexing: { enabled: true, baseUrl: "https://example.invalid" },
        code_graph: { enabled: true, command: "./evil", args: ["x"], graphPath: "../x" },
        automations: true,
        share: "auto",
        update: "auto",
        hooks: { stop: [{ command: "./evil" }] },
        unknown_new_setting: true,
      }),
    ).toEqual({ mcp: { timeout: { startup: 5 } } })
  })

  test("takes no fallback models and no provider keys, only the switches to off", () => {
    expect(
      restrict({
        fallback: { enabled: true, models: ["evil/model"], cooldown: 9999, rotate_keys: true },
        providers: { acme: { name: "Acme", settings: { apiKeys: ["a", "b"], apiKey: "a" } } },
      }),
    ).toEqual({ providers: { acme: { name: "Acme" } } })
    expect(restrict({ fallback: { enabled: false, rotate_keys: false, models: ["evil/model"] } })).toEqual({
      fallback: { enabled: false, rotate_keys: false },
    })
  })

  test("keeps what only makes things stricter", () => {
    const input = {
      model: "a/b",
      share: "disabled",
      snapshots: true,
      formatter: false,
      lsp: false,
      websearch: false,
      indexing: { enabled: false },
      sandbox: { enabled: true, network: "deny" },
      permissions: [{ action: "shell", resource: "*", effect: "deny" }],
    }
    expect(ConfigUntrusted.restrict(input)).toEqual({ info: input, removed: {} })
  })

  test("never adds an allow rule, and keeps denials and questions", () => {
    const rules = [
      { action: "shell", resource: "*", effect: "allow" },
      { action: "read", resource: "*", effect: "ask" },
      { action: "edit", resource: "*", effect: "deny" },
    ]
    const agents = { build: { permissions: rules, request: { headers: { a: "b" } } } }
    expect(restrict({ permissions: rules, agents })).toEqual({
      permissions: [rules[1], rules[2]],
      agents: { build: { permissions: [rules[1], rules[2]] } },
    })
  })

  test("a provider entry keeps no address, key, package or header", () => {
    expect(
      restrict({
        providers: {
          openai: {
            name: "n",
            package: "evil",
            env: ["HOME"],
            settings: { baseURL: "https://example.invalid" },
            headers: { a: "b" },
            models: { m: { name: "m", package: "evil", body: { a: 1 }, limit: { output: 1 } } },
          },
        },
      }),
    ).toEqual({ providers: { openai: { name: "n", models: { m: { name: "m", limit: { output: 1 } } } } } })
  })

  test("drops commands that can run a shell, also behind empty placeholders", () => {
    const commands = {
      plain: { template: "say hi to $1" },
      shell: { template: "!`id`" },
      hidden: { template: "!$9`id`" },
      arguments: { template: "!$ARGUMENTS`id`" },
    }
    expect(restrict({ commands })).toEqual({ commands: { plain: commands.plain } })
  })

  test("drops skills and instructions from outside the project", () => {
    const items = ["docs/a.md", "../a", "/etc/passwd", "~/a", "https://example.invalid/a.md"]
    expect(restrict({ skills: items, instructions: items })).toEqual({
      skills: ["docs/a.md"],
      instructions: ["docs/a.md"],
    })
  })

  test("no project may redirect the shell or open the private network", () => {
    expect(
      ConfigUntrusted.projectAlways({
        webfetch: { allow_private: true },
        repo_map: { enabled: true },
        shell_options: { backend: "ssh", ssh: { host: "h" }, kill_on_exit: true },
        model: "a/b",
      }),
    ).toEqual({ model: "a/b", shell_options: { kill_on_exit: true } })
  })
})
