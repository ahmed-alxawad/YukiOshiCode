import { describe, expect } from "bun:test"
import { Effect } from "effect"
import { cliIt, type CliFixture } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { config, globalConfig, requestToolResults, runtimeEnv } from "./helpers"

// A local server that records every hit: the private-address protection must refuse a
// loopback fetch before any connection, so the hit counter proves whether one was made.
const serveHitCounter = () =>
  Effect.gen(function* () {
    let hits = 0
    const server = Bun.serve({
      port: 0,
      hostname: "127.0.0.1",
      fetch() {
        hits++
        return new Response("secret internal data", { headers: { "content-type": "text/plain" } })
      },
    })
    yield* Effect.addFinalizer(() => Effect.sync(() => server.stop(true)))
    return { url: server.url.toString(), hits: () => hits }
  })

// Releases offer the webfetch tool itself; local and dev builds reach the web through fetch in Code Mode.
const releaseFlags = { YUKIOSHI_FLAGS: "-full_codemode" }
const pushWebfetchTurn = (llm: CliFixture["llm"], url: string) =>
  llm.push(reply().tool("webfetch", { url }), reply().text("done"))

describe("webfetch private-address protection (e2e)", () => {
  cliIt.live(
    "an allow rule plus a loopback URL is refused in an unattended run before connecting",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const target = yield* serveHitCounter()
        yield* pushWebfetchTurn(llm, target.url)

        const result = yield* yukioshi.run("fetch the internal page", {
          env: { ...releaseFlags, ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url, { permission: { webfetch: "allow" } }) },
        })

        expect(result.exitCode).toBe(0)
        expect(result.stderr).toContain("private or local address")
        expect(target.hits()).toBe(0)

        // The model sees WHY the tool call failed in its next request.
        const inputs = yield* llm.inputs
        const last = inputs[inputs.length - 1]!
        expect(requestToolResults(last).join("\n")).toContain("refused before connecting")
      }),
    120_000,
  )

  cliIt.live(
    "webfetch.allow_private in global config fetches the loopback address",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        globalConfig(home, { webfetch: { allow_private: true } })
        const target = yield* serveHitCounter()
        yield* pushWebfetchTurn(llm, target.url)

        const result = yield* yukioshi.run("fetch the internal page", {
          env: { ...releaseFlags, ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) },
        })

        expect(result.exitCode).toBe(0)
        expect(target.hits()).toBe(1)
      }),
    120_000,
  )

  cliIt.live(
    "webfetch.allow_private in project-level config does not disable the refusal",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const target = yield* serveHitCounter()
        yield* pushWebfetchTurn(llm, target.url)

        const result = yield* yukioshi.run("fetch the internal page", {
          env: {
            ...releaseFlags,
            ...runtimeEnv(home),
            // YUKIOSHI_CONFIG_CONTENT is merged as project-level config (config.ts runs it
            // through projectConfig), so this is the project-config attempt.
            YUKIOSHI_CONFIG_CONTENT: config(llm.url, {
              webfetch: { allow_private: true },
              permission: { webfetch: "allow" },
            }),
          },
        })

        expect(result.exitCode).toBe(0)
        expect(result.stderr).toContain("private or local address")
        expect(target.hits()).toBe(0)
      }),
    120_000,
  )

  for (const allowed of [false, true])
    cliIt.live(
      `fetch in Code Mode ${allowed ? "reaches a loopback address the global config allows" : "refuses a loopback address in an unattended run"}`,
      ({ home, llm, yukioshi }) =>
        Effect.gen(function* () {
          if (allowed) globalConfig(home, { webfetch: { allow_private: true } })
          const target = yield* serveHitCounter()
          yield* llm.push(
            reply().tool("execute", { code: `return await (await fetch(${JSON.stringify(target.url)})).text()` }),
            reply().text("done"),
          )
          const result = yield* yukioshi.run("fetch the internal page", {
            env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url, { permission: { webfetch: "allow" } }) },
          })
          expect(result.exitCode).toBe(0)
          expect(target.hits()).toBe(allowed ? 1 : 0)
        }),
      120_000,
    )

})
