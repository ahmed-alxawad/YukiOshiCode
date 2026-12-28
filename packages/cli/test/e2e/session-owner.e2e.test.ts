import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { config, requestText, runtimeEnv } from "./helpers"

describe("one process per session", () => {
  cliIt.live(
    "a second run is refused while the first lives and takes over once it is killed",
    ({ home, llm, opencode }) =>
      Effect.gen(function* () {
        const options = {
          cwd: home,
          env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
        }
        yield* llm.push(reply().hang())
        const first = yield* opencode.startRun("first question", { ...options, extraArgs: ["--standalone"] })
        // Its turn is at the model: the session is claimed.
        yield* llm.wait(1)

        const second = () =>
          opencode.run("second question", { ...options, extraArgs: ["--standalone", "--continue"] })
        const refused = yield* second()
        expect(refused.exitCode).not.toBe(0)
        expect(refused.stderr).toContain("in use by another yukioshi process")
        expect(yield* llm.calls).toBe(1)

        first.kill()
        yield* first.result
        yield* llm.text("answer after takeover")

        // The killed run's private server notices the closed pipe a moment later.
        const takeover: Effect.Effect<Effect.Success<ReturnType<typeof second>>, unknown, never> = second().pipe(
          Effect.flatMap((result) =>
            result.stderr.includes("in use by another yukioshi process")
              ? Effect.sleep("500 millis").pipe(Effect.andThen(Effect.suspend(() => takeover)))
              : Effect.succeed(result),
          ),
        )
        const taken = yield* takeover.pipe(Effect.timeout("60 seconds"))
        opencode.expectExit(taken, 0)
        expect(taken.stdout).toContain("answer after takeover")
        const sent = requestText((yield* llm.inputs).at(-1)!)
        expect(sent).toContain("first question")
        expect(sent).toContain("second question")
      }),
    300_000,
  )
})
