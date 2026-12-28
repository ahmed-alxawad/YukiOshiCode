import { describe, expect } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs"
import path from "node:path"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { testProviderConfig } from "../lib/test-provider"
import { config, globalConfig, requestText, runtimeEnv, testShell } from "./helpers"

// Each reply costs $1.50: 10 input and 5 output tokens at $100,000 per million tokens.
function pricedConfig(url: string, extra: Record<string, unknown> = {}) {
  const base = testProviderConfig(url)
  base.provider.test.models["test-model"].cost = { input: 100_000, output: 100_000 }
  return JSON.stringify({ ...base, ...testShell, ...extra })
}

// The goal reviewer of this program answers with one line of JSON.
const verdict = (verdict: "done" | "continue" | "blocked", reason: string) =>
  reply().text(JSON.stringify({ verdict, reason })).stop()

// The shell tool is a Code Mode tool here: the model calls execute and runs the shell inside it.
const touch = (file: string) =>
  reply()
    .tool("execute", {
      code: `return await tools.shell(${JSON.stringify({ command: `touch ${file}`, description: `create ${file}` })})`,
    })
    .usage({ input: 10, output: 5 })

describe("headless run", () => {
  cliIt.live(
    "--output-schema prints only the answer, as JSON, on stdout",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        // This program asks for the JSON in the prompt instead of offering a StructuredOutput tool.
        yield* llm.push(reply().text('{"answer":"42","files":3}').stop())
        const schema = {
          type: "object",
          properties: { answer: { type: "string" }, files: { type: "number" } },
          required: ["answer", "files"],
        }
        const result = yield* opencode.run("how many files are there", {
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
          extraArgs: ["--output-schema", JSON.stringify(schema)],
        })
        opencode.expectExit(result, 0)
        expect(result.stdout.trim()).toBe('{"answer":"42","files":3}')
        expect(requestText((yield* llm.inputs)[0]!)).toContain(JSON.stringify(JSON.stringify(schema)).slice(1, -1))
      }),
    300_000,
  )

  cliIt.live(
    "--max-turns stops before the next turn and exits with 5",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        yield* llm.push(touch("t1"), touch("t2"), touch("t3"), touch("t4"))
        yield* llm.text("made all four")
        const result = yield* opencode.run("make four files", {
          cwd: home,
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
          extraArgs: ["--max-turns", "2", "--dangerously-skip-permissions"],
        })
        expect(result.exitCode).toBe(5)
        expect(result.stderr).toContain("Stopped at --max-turns 2.")
        expect(fs.existsSync(path.join(home, "t2"))).toBe(true)
        expect(fs.existsSync(path.join(home, "t3"))).toBe(false)
      }),
    300_000,
  )

  cliIt.live(
    "--max-cost and the budget setting stop the run with exit code 6",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        yield* llm.push(touch("c1"), touch("c2"), touch("c3"))
        yield* llm.text("made them")
        const capped = yield* opencode.run("make three files", {
          cwd: home,
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: pricedConfig(llm.url) },
          extraArgs: ["--max-cost", "2.5", "--dangerously-skip-permissions"],
        })
        expect(capped.exitCode).toBe(6)
        expect(capped.stderr).toContain("Stopped at --max-cost 2.5 dollars.")
        expect(fs.existsSync(path.join(home, "c2"))).toBe(true)
        expect(fs.existsSync(path.join(home, "c3"))).toBe(false)

        yield* llm.reset
        yield* llm.push(touch("b1"), touch("b2"), touch("b3"))
        yield* llm.text("made them")
        const budget = yield* opencode.run("make three more files", {
          cwd: home,
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: pricedConfig(llm.url, { budget: { session: 2.5 } }) },
          extraArgs: ["--dangerously-skip-permissions"],
        })
        expect(budget.exitCode).toBe(6)
        expect(budget.stderr).toContain("Session budget of $2.50 reached")
        expect(fs.existsSync(path.join(home, "b3"))).toBe(false)
      }),
    300_000,
  )

  cliIt.live(
    "a goal that needs you exits with 3, and --format json ends with a result event",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        const env = (extra: Record<string, unknown> = {}) => ({
          ...runtimeEnv(home),
          YUKIOSHI_CONFIG_CONTENT: config(llm.url, extra),
        })

        yield* llm.push(
          reply().text("Which database should the data go to?").stop(),
          verdict("blocked", "it needs your decision on the database"),
        )
        const blocked = yield* opencode.run("migrate the data", { command: "goal", env: env() })
        expect(blocked.exitCode).toBe(3)
        expect(blocked.stderr).toContain("Goal paused: it needs your decision on the database")

        yield* llm.push(reply().text("Said hello").stop(), verdict("done", "it said hello"))
        const done = yield* opencode.run("say hello", { command: "goal", format: "json", env: env() })
        opencode.expectExit(done, 0)
        const last = JSON.parse(done.stdout.trim().split("\n").at(-1)!)
        expect(last).toMatchObject({ type: "result", exit_code: 0 })
      }),
    300_000,
  )

  cliIt.live(
    "--format json's result event says why the run ended and how many turns it took",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        yield* llm.push(reply().text("Said hello").stop(), verdict("done", "it said hello"))
        const done = yield* opencode.run("say hello", {
          command: "goal",
          format: "json",
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
        })
        const last = JSON.parse(done.stdout.trim().split("\n").at(-1)!)
        expect(last).toMatchObject({ type: "result", exit_code: 0, reason: "done", turns: 1 })
      }),
    300_000,
  )

  cliIt.live(
    "--format json ends with the result event when the request itself fails",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        const failed = yield* opencode.run("say hello", {
          command: "no-such-command",
          format: "json",
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
        })
        const events = failed.stdout
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line))
        expect(events.map((event) => event.type)).toEqual(["error", "result"])
        expect(events.at(-1)).toMatchObject({ exit_code: 1, reason: "error", turns: 0 })
        expect(failed.exitCode).toBe(1)
      }),
    300_000,
  )

  cliIt.live(
    "a goal that uses all its rounds exits with 4 and says so",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        // The inline config is restricted like the untrusted project it runs in, so the limit is the user's own.
        globalConfig(home, { goal: { max_rounds: 1 } })
        const env = { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) }
        yield* llm.push(
          reply().text("Fixed the first test").stop(),
          verdict("continue", "two tests still fail"),
          reply().text("Fixed the second test").stop(),
        )
        const rounds = yield* opencode.run("make the tests pass", { command: "goal", env })
        expect(rounds.exitCode).toBe(4)
        expect(rounds.stderr).toContain("Goal paused: Reached the limit of 1 rounds")
      }),
    300_000,
  )
})
