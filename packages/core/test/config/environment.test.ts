import { describe, expect, test } from "bun:test"
import { Schema } from "effect"
import { ConfigEnvironment } from "@yukioshi/core/config/environment"
import { ConfigNormalize } from "@yukioshi/core/config/normalize"
import { Info } from "@yukioshi/schema/config"

describe("documented environment variables", () => {
  test("off and empty values change nothing", () => {
    expect(ConfigEnvironment.fromEnvironment({ YUKIOSHI_DISABLE_SHARE: "0" })).toEqual({ config: {}, errors: [] })
    expect(ConfigEnvironment.fromEnvironment({ YUKIOSHI_DISABLE_SHARE: "" })).toEqual({ config: {}, errors: [] })
  })

  test("switches map to the setting they name", () => {
    const { config, errors } = ConfigEnvironment.fromEnvironment({
      YUKIOSHI_DISABLE_SHARE: "1",
      YUKIOSHI_DISABLE_AUTOCOMPACT: "true",
      YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS: "1",
      YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS: "1",
    })
    expect(errors).toEqual([])
    expect(config).toEqual({
      share: "disabled",
      compaction: { auto: false },
      subagents: { parallel: true, background: true },
    })
  })

  test("web search stays off until a provider is named or switched on", () => {
    expect(ConfigEnvironment.fromEnvironment({}).config).toEqual({})
    expect(ConfigEnvironment.fromEnvironment({ YUKIOSHI_ENABLE_EXA: "1" }).config).toEqual({ websearch: { provider: "exa" } })
    expect(ConfigEnvironment.fromEnvironment({ YUKIOSHI_EXPERIMENTAL_PARALLEL: "1" }).config).toEqual({
      websearch: { provider: "parallel" },
    })
    expect(
      ConfigEnvironment.fromEnvironment({ YUKIOSHI_ENABLE_EXA: "1", YUKIOSHI_WEBSEARCH_PROVIDER: "tavily" }).config,
    ).toEqual({ websearch: { provider: "tavily" } })
    expect(ConfigEnvironment.fromEnvironment({ YUKIOSHI_WEBSEARCH_PROVIDER: "unknown" }).config).toEqual({})
  })

  test("YUKIOSHI_PERMISSION is merged as the permission object", () => {
    const { config } = ConfigEnvironment.fromEnvironment({ YUKIOSHI_PERMISSION: '{"bash":{"*":"ask"}}' })
    expect(config).toEqual({ permission: { bash: { "*": "ask" } } })
  })

  test("a malformed YUKIOSHI_PERMISSION is reported without its value", () => {
    const { config, errors } = ConfigEnvironment.fromEnvironment({ YUKIOSHI_PERMISSION: '{"secret-token": ' })
    expect(config).toEqual({})
    expect(errors.length).toBe(1)
    expect(errors.join("\n")).not.toContain("secret-token")
  })

  test("the mapped settings decode into the config", () => {
    const { config } = ConfigEnvironment.fromEnvironment({
      YUKIOSHI_DISABLE_SHARE: "1",
      YUKIOSHI_DISABLE_AUTOCOMPACT: "1",
      YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS: "1",
    })
    const result = ConfigNormalize.normalize(config)
    expect(result.type).toBe("normalized")
    if (result.type !== "normalized") throw new Error("expected normalized config")
    expect(result.diagnostics).toEqual([])
    const info = Schema.decodeUnknownSync(Info, { errors: "all", onExcessProperty: "ignore" })(result.encoded)
    expect(info.share).toBe("disabled")
    expect(info.compaction?.auto).toBe(false)
    expect(info.subagents?.parallel).toBe(true)
  })
})
