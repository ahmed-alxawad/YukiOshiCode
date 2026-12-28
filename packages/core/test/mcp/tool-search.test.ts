import { describe, expect } from "bun:test"
import { ConfigToolSearch } from "@yukioshi/schema/config/tool-search"
import { PermissionPolicy } from "@yukioshi/core/permission/policy"
import { Session } from "@yukioshi/core/session"
import { McpTool } from "@yukioshi/core/tool/mcp"
import { Effect, Layer } from "effect"
import { testEffect } from "../lib/effect"
import { permissionLayer } from "../lib/permission"
import { codeModeListings, toolIdentity } from "../lib/tool"
import { serve } from "./fixture/http"
import { remote, world } from "./harness"

const it = testEffect(Layer.empty)
const SESSION = Session.ID.make("ses_mcp_tool_search")
const ECHO = McpTool.name("fixture", "echo")

// The fixture's `echo` reached as the session context offers it: the tool_search setting decides which MCP tools
// stay direct, and the rest are only listed by name in the Code Mode catalog.
const setup = (toolSearch: ConfigToolSearch.Info, policy?: PermissionPolicy.Policy) =>
  Effect.gen(function* () {
    const server = yield* serve({ era: "modern" })
    // Every call is allowed; the denial test removes the tool through the policy instead.
    const permission = permissionLayer({ assert: () => Effect.void })
    const place = yield* (yield* world).open({ servers: { fixture: remote(server.url) }, toolSearch, permission })
    yield* place.settled("fixture")
    yield* place.mcpTool.flush
    const direct = yield* place.mcpTool.direct(toolSearch)
    // Through the snapshot the policy belongs to, as the session context builds it.
    const snapshot = yield* place.tools.snapshot(policy, { tools: { direct } })
    const execute = (name: string, input: Record<string, unknown>) =>
      snapshot
        .execute({ sessionID: SESSION, ...toolIdentity, call: { type: "tool-call", id: `call_${name}`, name, input } })
        .pipe(
          Effect.map((result) => ({ status: "completed" as const, ...result })),
          Effect.catchTag("Tool.Error", (error) => Effect.succeed({ status: "error" as const, error })),
        )
    const run = (code: string) => execute("execute", { code })
    const call = execute
    return { snapshot, run, call }
  })

const auto = new ConfigToolSearch.Info({})
const names = (snapshot: { readonly definitions: ReadonlyArray<{ readonly name: string }> }) =>
  snapshot.definitions.map((definition) => definition.name)
const listed = (snapshot: { readonly codeModeCatalog?: Parameters<typeof codeModeListings>[0] }) =>
  snapshot.codeModeCatalog ? codeModeListings(snapshot.codeModeCatalog).map((tool) => tool.path) : []

describe("MCP tool search setting", () => {
  it.live("auto keeps a few MCP tools direct", () =>
    Effect.gen(function* () {
      const { snapshot } = yield* setup(auto)
      expect(names(snapshot)).toContain(ECHO)
      expect(listed(snapshot)).not.toContain("fixture.echo")
    }),
  )

  it.live("auto over the threshold sends MCP tools by name only, and the model can still call them", () =>
    Effect.gen(function* () {
      const { snapshot, run } = yield* setup(new ConfigToolSearch.Info({ threshold: 1 }))
      expect(names(snapshot)).not.toContain(ECHO)
      expect(listed(snapshot)).toContain("fixture.echo")
      const result = yield* run("return await tools.fixture.echo({})")
      expect(result.status).toBe("completed")
      if (result.status === "completed")
        expect(JSON.parse(result.output?.output ?? "null")).toMatchObject({ sessionID: SESSION })
    }),
  )

  it.live("false keeps every MCP tool direct, even over the threshold, and the tool is callable", () =>
    Effect.gen(function* () {
      const { snapshot, call } = yield* setup(new ConfigToolSearch.Info({ enabled: false, threshold: 1 }))
      expect(names(snapshot)).toContain(ECHO)
      expect(listed(snapshot)).not.toContain("fixture.echo")
      expect(yield* call(ECHO, {})).toMatchObject({ output: { sessionID: SESSION } })
    }),
  )

  it.live("true sends MCP tools by name only, even far under the threshold", () =>
    Effect.gen(function* () {
      const { snapshot } = yield* setup(new ConfigToolSearch.Info({ enabled: true, threshold: 1_000_000 }))
      expect(names(snapshot)).not.toContain(ECHO)
      expect(listed(snapshot)).toContain("fixture.echo")
    }),
  )

  it.live("a denied MCP tool is neither listed nor callable, in either mode", () =>
    Effect.gen(function* () {
      const policy = PermissionPolicy.fromRules([{ action: ECHO, resource: "*", effect: "deny" }])
      for (const setting of [auto, new ConfigToolSearch.Info({ threshold: 1 }), new ConfigToolSearch.Info({ enabled: false })]) {
        const { snapshot, run } = yield* setup(setting, policy)
        expect(names(snapshot)).not.toContain(ECHO)
        expect(listed(snapshot)).not.toContain("fixture.echo")
        // A call that got through would echo the session back.
        expect(JSON.stringify(yield* run("return await tools.fixture.echo({})"))).not.toContain(SESSION)
      }
    }),
  )
})
