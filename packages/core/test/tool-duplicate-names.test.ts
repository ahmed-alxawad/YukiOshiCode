import { describe, expect } from "bun:test"
import { Effect, Layer, Logger, Schema } from "effect"
import { testEffect } from "./lib/effect"
import { permissionLayer } from "./lib/permission"
import { world } from "./mcp/harness"

const it = testEffect(Layer.empty)

const tool = (description: string) => ({
  name: "click",
  options: { namespace: "browser", codemode: false as const },
  description,
  input: Schema.Struct({}),
  output: Schema.String,
  execute: () => Effect.succeed({ output: description }),
})

describe("built-in tools with the same full name", () => {
  it.live("warn once, and the later registration wins", () => {
    const warnings: unknown[] = []
    const logger = Logger.make(({ logLevel, message }) => {
      if (logLevel === "Warn") warnings.push(message)
    })
    return Effect.gen(function* () {
      const places = yield* world
      const place = yield* places.open({
        servers: {},
        permission: permissionLayer({ assert: () => Effect.void }),
      })
      yield* place.tools.transform((editor) => {
        editor.add(tool("first"))
        editor.add(tool("second"))
      })
      const description = yield* place.tools
        .snapshot()
        .pipe(Effect.map((snapshot) => snapshot.definitions.find((item) => item.name === "browser_click")?.description))
      expect(description).toBe("second")
      expect(warnings).toEqual([["Tool name registered twice; the later registration wins", { tool: "browser_click" }]])
    }).pipe(Effect.provide(Logger.layer([logger])))
  })

  it.live("stay silent for names that are unique", () => {
    const warnings: unknown[] = []
    const logger = Logger.make(({ logLevel, message }) => {
      if (logLevel === "Warn") warnings.push(message)
    })
    return Effect.gen(function* () {
      const places = yield* world
      const place = yield* places.open({
        servers: {},
        permission: permissionLayer({ assert: () => Effect.void }),
      })
      yield* place.tools.transform((editor) => {
        editor.add({ ...tool("only"), name: "open" })
      })
      expect(warnings).toEqual([])
    }).pipe(Effect.provide(Logger.layer([logger])))
  })
})
