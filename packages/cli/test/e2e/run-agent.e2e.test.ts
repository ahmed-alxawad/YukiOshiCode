import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { config, runtimeEnv } from "./helpers"

describe("run --agent", () => {
  cliIt.live(
    "run --agent plan starts the plan agent by its display name",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        yield* llm.push(reply().text("planned the change").stop())
        const result = yield* opencode.run("plan a change", {
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
          extraArgs: ["--agent", "plan"],
        })
        opencode.expectExit(result, 0)
        expect(result.stderr).not.toContain("Agent not found")
        expect(result.stdout).toContain("planned the change")
      }),
    300_000,
  )
})
