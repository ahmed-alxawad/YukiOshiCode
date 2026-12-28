import { describe, expect } from "bun:test"
import { Effect, Logger } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { ConfigVariable } from "@yukioshi/core/config/variable"
import { FSUtil } from "@yukioshi/util/fs-util"
import { it } from "../lib/effect"

const layer = AppNodeBuilder.build(FSUtil.node)

describe("ignored project environment notice", () => {
  it.effect("warns that an untrusted project's {env:} values are ignored", () => {
    const warnings: string[] = []
    const capture = Logger.make(({ logLevel, message }) => {
      if (String(logLevel).toLowerCase().includes("warn")) warnings.push(String(message))
    })
    return Effect.gen(function* () {
      yield* ConfigVariable.substitute({
        type: "virtual",
        source: "project",
        dir: "/project",
        text: '{ "key": "{env:SCOPE_KEY}" }',
        env: { SCOPE_KEY: "secret" },
        project: { root: "/project", trusted: false },
      })
      expect(warnings.some((text) => text.includes("ignored until the project is trusted"))).toBe(true)
    }).pipe(Effect.provide(layer), Effect.provide(Logger.layer([capture])))
  })

  it.effect("does not warn for a trusted project", () => {
    const warnings: string[] = []
    const capture = Logger.make(({ logLevel, message }) => {
      if (String(logLevel).toLowerCase().includes("warn")) warnings.push(String(message))
    })
    return Effect.gen(function* () {
      yield* ConfigVariable.substitute({
        type: "virtual",
        source: "project",
        dir: "/project",
        text: '{ "key": "{env:SCOPE_KEY}" }',
        env: { SCOPE_KEY: "secret" },
        project: { root: "/project", trusted: true },
      })
      expect(warnings.some((text) => text.includes("ignored until the project is trusted"))).toBe(false)
    }).pipe(Effect.provide(layer), Effect.provide(Logger.layer([capture])))
  })
})
