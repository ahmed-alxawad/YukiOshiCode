import { describe, expect } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs"
import path from "node:path"
import { reply } from "../lib/llm-server"
import { cliIt } from "../lib/cli-process"
import { config, globalConfig, runtimeEnv } from "./helpers"

describe("a read-only mode without a sandbox", () => {
  cliIt.live(
    "a non-interactive run refuses its shell command, also with --dangerously-skip-permissions",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        globalConfig(home, { sandbox: { enabled: false }, default_agent: "plan" })
        const marker = path.join(home, "ran")
        yield* llm.push(reply().tool("shell", { command: `touch '${marker}'` }))
        yield* llm.text("finished")
        const result = yield* yukioshi.run("look around", {
          env: { ...runtimeEnv(home), YUKIOSHI_DB: `${home}-data/shell.db`, YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
          extraArgs: ["--dangerously-skip-permissions"],
        })
        expect(result.stderr).toContain("Turn on the sandbox or use Build mode")
        expect(fs.existsSync(marker)).toBe(false)
      }),
    300_000,
  )
})
