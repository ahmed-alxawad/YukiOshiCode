import { describe, expect } from "bun:test"
import { Effect } from "effect"
import path from "node:path"
import { reply } from "../lib/llm-server"
import { cliIt, type CliFixture } from "../lib/cli-process"
import { config, globalConfig, occurrences, runtimeEnv } from "./helpers"

function budgetEnv(home: string, url: string) {
  return {
    ...runtimeEnv(home),
    YUKIOSHI_DB: `${home}-data/budget.db`,
    YUKIOSHI_CONFIG_CONTENT: config(url),
  }
}

function sessionBudget(report: boolean) {
  return ({ home, llm, yukioshi }: CliFixture) =>
    Effect.gen(function* () {
      globalConfig(home, { budget: { tokens: { session: 20 } } })
      yield* llm.text("first", { usage: { input: 10, output: 10 } })
      const env = budgetEnv(home, llm.url)
      const first = yield* yukioshi.run("first turn", { env })
      yukioshi.expectExit(first, 0)
      expect(yield* llm.calls).toBe(1)

      const second = yield* yukioshi.run("second turn", { env, extraArgs: ["--continue"] })
      expect(yield* llm.calls).toBe(1)
      if (!report) return
      expect(second.exitCode).toBe(6)
      expect(second.stderr).toContain("Session budget of 20 tokens reached")
      expect(second.stderr).toContain("Raise budget.tokens.session")
    })
}

function dailyBudget(report: boolean) {
  return ({ home, llm, yukioshi }: CliFixture) =>
    Effect.gen(function* () {
      globalConfig(home, { budget: { tokens: { daily: 12 } } })
      yield* llm.text("first", { usage: { input: 7, output: 5 } })
      const env = budgetEnv(home, llm.url)
      const first = yield* yukioshi.run("first session", { env })
      yukioshi.expectExit(first, 0)
      expect(yield* llm.calls).toBe(1)

      const titles = yield* llm.titles
      const second = yield* yukioshi.run("new session", { env })
      expect(yield* llm.calls).toBe(1)
      if (!report) return
      // Naming the new session is a model request too.
      expect(yield* llm.titles).toBe(titles)
      expect(second.exitCode).toBe(6)
      expect(second.stderr).toContain("Daily budget of 12 tokens reached")
      expect(second.stderr).toContain("Raise budget.tokens.daily")
    })
}

function warning(report: boolean) {
  return ({ home, llm, yukioshi }: CliFixture) =>
    Effect.gen(function* () {
      globalConfig(home, { budget: { tokens: { session: 100 } } })
      const file = path.join(home, "warning.txt")
      yield* Effect.promise(() => Bun.write(file, "budget warning fixture"))
      yield* llm.push(reply().tool("read", { filePath: file }).usage({ input: 60, output: 20 }))
      yield* llm.text("finished", { usage: { input: 1, output: 1 } })
      const result = yield* yukioshi.run("read the fixture", {
        env: budgetEnv(home, llm.url),
        extraArgs: ["--dangerously-skip-permissions"],
      })
      yukioshi.expectExit(result, 0)
      expect(yield* llm.calls).toBe(2)
      if (!report) return
      expect(result.stderr).toContain("Session budget is at 80% (80 tokens of 100 tokens used)")
      expect(result.stderr).toContain("Raise budget.tokens.session")
      expect(occurrences(result.stderr, "Session budget is at 80%")).toBe(1)
    })
}

describe("spending limits", () => {
  cliIt.live("a session token budget: the run says so and exits with 6", sessionBudget(true), 300_000)
  cliIt.live("a daily token budget: the run says so, exits with 6 and asks for no title", dailyBudget(true), 300_000)
  cliIt.live("an 80 percent warning appears once before the next model call", warning(true), 300_000)

  cliIt.live(
    "run exits with code 6 when a budget blocks the turn",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        globalConfig(home, { budget: { tokens: { session: 1 } } })
        yield* llm.text("charged", { usage: { input: 1, output: 0 } })
        const env = budgetEnv(home, llm.url)
        const first = yield* yukioshi.run("consume budget", { env })
        yukioshi.expectExit(first, 0)

        const blocked = yield* yukioshi.run("must fail", {
          env,
          format: "json",
          extraArgs: ["--continue"],
        })
        expect(blocked.exitCode).toBe(6)
        const events = yukioshi.parseJsonEvents(blocked.stdout)
        expect(events.some((event) => event.type === "error" && JSON.stringify(event).includes("budget.tokens.session"))).toBe(
          true,
        )
        expect(events.at(-1)).toMatchObject({ type: "result", exit_code: 6, reason: "budget" })
      }),
    300_000,
  )
})
