import { describe, expect } from "bun:test"
import { Effect } from "effect"
import path from "node:path"
import { reply } from "../lib/llm-server"
import { cliIt } from "../lib/cli-process"
import { config, runtimeEnv } from "./helpers"

// Invented values in the shape of a GitHub token.
const inPrompt = "ghp_promptpromptpromptpromptpromptprompt"
const inFile = "ghp_123456789012345678901234567890123456"

describe("secret masking", () => {
  cliIt.live(
    "masks secrets in what leaves the program and writes the real value back",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const file = path.join(home, "settings.txt")
        yield* Effect.promise(() => Bun.write(file, `token = ${inFile}\n`))
        yield* llm.push(reply().tool("read", { path: file }))
        yield* llm.push(
          reply().tool("write", { path: file, content: "token = [REDACTED:github-token]\nchecked = true\n" }),
        )
        yield* llm.text("finished")
        const result = yield* yukioshi.run(`check ${file} with my token ${inPrompt}`, {
          env: { ...runtimeEnv(home), YUKIOSHI_DB: `${home}-data/redaction.db`, YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
          extraArgs: ["--dangerously-skip-permissions"],
        })
        yukioshi.expectExit(result, 0)
        expect(yield* llm.calls).toBe(3)

        const sent = JSON.stringify(yield* llm.hits)
        expect(sent).toContain("[REDACTED:github-token]")
        expect(sent).toContain("token = [REDACTED:github-token]")
        expect(sent).not.toContain(inPrompt)
        expect(sent).not.toContain(inFile)
        expect(yield* Effect.promise(() => Bun.file(file).text())).toBe(`token = ${inFile}\nchecked = true\n`)
      }),
    300_000,
  )
})
