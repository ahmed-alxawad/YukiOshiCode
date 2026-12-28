import { describe, expect } from "bun:test"
import { McpTarget } from "@yukioshi/core/mcp/target"
import { Effect, Layer, Result, Schema } from "effect"
import { testEffect } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { world, remote } from "./mcp/harness"
import { serve } from "./mcp/fixture/http"

const it = testEffect(Layer.empty)

const tool = (description: string) => ({
  name: "echo",
  options: { namespace: "direct", codemode: false as const },
  description,
  input: Schema.Struct({}),
  output: Schema.String,
  execute: () => Effect.succeed({ output: description }),
})

describe("MCP tool names that collide with built-in tools", () => {
  it.live("leave the built-in in place, whichever of the two comes first", () =>
    Effect.gen(function* () {
      const server = yield* serve({ era: "modern" })
      const places = yield* world
      const place = yield* places.open({
        servers: { direct: remote(server.url, { codemode: false }) },
        permission: permissionLayer({ assert: () => Effect.void }),
      })
      yield* place.settled("direct")
      yield* place.mcpTool.flush
      const description = () =>
        place.tools
          .snapshot()
          .pipe(Effect.map((snapshot) => snapshot.definitions.find((item) => item.name === "direct_echo")?.description))
      expect(yield* description()).toBeDefined()

      // Added after the server's tool.
      yield* place.tools.transform((editor) => editor.add(tool("built-in")))
      expect(yield* description()).toBe("built-in")
      // And a server's tool that arrives after the built-in.
      yield* place.tools.transform((editor) => editor.addExternal(tool("server")))
      expect(yield* description()).toBe("built-in")
    }),
  )

  it.live("refuse a server URL that is not http or https", () =>
    Effect.sync(() => {
      for (const url of ["file:///etc/passwd", "ftp://host/path", "data:text/plain,hi", "javascript:alert(1)"])
        expect(Result.isFailure(McpTarget.remote("bad", { type: "remote", url }))).toBe(true)
      expect(Result.isSuccess(McpTarget.remote("ok", { type: "remote", url: "http://127.0.0.1:1/mcp" }))).toBe(true)
    }),
  )
})
