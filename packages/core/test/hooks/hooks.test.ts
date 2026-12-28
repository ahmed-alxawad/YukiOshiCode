import { describe, expect, test } from "bun:test"
import path from "node:path"
import { Effect, Logger } from "effect"
import { AppProcess } from "@yukioshi/util/process"
import * as ShellSelect from "../../src/shell/select"
import type { Entry } from "@yukioshi/schema/config"
import { HookSources } from "../../src/hooks/sources"
import { HooksRunner } from "../../src/hooks/runner"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import * as HttpHook from "../../src/hooks/http"

const commandOf = (hook: object) => ("command" in hook ? String(hook.command) : "")
const global = "/home/user/.config/yukioshi"
const project = "/work/repo"

function doc(folder: string, hooks: object): Entry {
  return { type: "document", path: path.join(folder, "yukioshi.json"), info: { hooks } } as unknown as Entry
}

describe("hook matchers", () => {
  test("a matcher selects tools case-insensitively, like Claude Code's names", () => {
    const hook = { command: "true", matcher: "Bash|Edit" }
    expect(HooksRunner.matches("PreToolUse", hook, "bash")).toBe(true)
    expect(HooksRunner.matches("PreToolUse", hook, "read")).toBe(false)
  })

  test("a missing or star matcher applies to every tool", () => {
    expect(HooksRunner.matches("PostToolUse", { command: "true" }, "anything")).toBe(true)
    expect(HooksRunner.matches("PostToolUse", { command: "true", matcher: "*" }, "anything")).toBe(true)
  })

  test("an invalid matcher fails closed only for PreToolUse", () => {
    const hook = { command: "true", matcher: "(" }
    expect(HooksRunner.matches("PreToolUse", hook, "bash")).toBe(true)
    expect(HooksRunner.matches("PostToolUse", hook, "bash")).toBe(false)
  })
})

describe("hook decisions", () => {
  test("JSON block, context and deny output are read", () => {
    expect(HooksRunner.decide("PreToolUse", '{"decision":"block","reason":"no rm"}')).toEqual({ blocked: "no rm" })
    expect(HooksRunner.decide("SessionStart", "hello")).toEqual({ context: "hello" })
    expect(HooksRunner.decide("PreToolUse", "plain text")).toEqual({})
    expect(HooksRunner.decide("PostToolUse", '{"hookSpecificOutput":{"updatedToolOutput":"short"}}')).toEqual({
      replaced: "short",
    })
    expect(HooksRunner.decide("PreToolUse", '{"hookSpecificOutput":{"updatedToolOutput":"short"}}')).toEqual({})
    expect(HooksRunner.isGarbage('{"decision":"blo')).toBe(true)
    expect(HooksRunner.isGarbage('{"decision":"block"}')).toBe(false)
    expect(HooksRunner.isGarbage("plain text")).toBe(false)
    expect(
      HooksRunner.decide(
        "PreToolUse",
        '{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"x"}}',
      ),
    ).toEqual({ blocked: "x" })
  })
})

describe("hook sources", () => {
  const entries = [
    doc(global, { preToolUse: [{ command: "guard", failClosed: true }] }),
    doc(project, {
      preToolUse: [{ command: "project" }],
      stop: [{ type: "http", url: "https://example.com/hook", allowPrivateAddress: true }],
    }),
  ]

  test("an untrusted project contributes no hooks, the global config still applies", () => {
    const set = HookSources.hookSet(entries, global, false)
    expect(set.PreToolUse?.map(commandOf)).toEqual(["guard"])
    expect(set.Stop).toBeUndefined()
  })

  test("a trusted project adds its hooks, but not the private-address opt-in", () => {
    const set = HookSources.hookSet(entries, global, true)
    expect(set.PreToolUse?.map(commandOf)).toEqual(["guard", "project"])
    const http = set.Stop?.[0] as { allowPrivateAddress?: boolean }
    expect(http.allowPrivateAddress).toBeUndefined()
  })
})

describe("HTTP hooks", () => {
  test("a private destination is refused unless the global config opted in", async () => {
    const server = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: () => new Response("{}") })
    try {
      const hook = { type: "http" as const, url: `http://127.0.0.1:${server.port}/hook` }
      const refused = await HttpHook.post({ hook, body: "{}", allowPrivate: false })
      expect(refused.kind).toBe("error")
      const allowed = await HttpHook.post({ hook, body: "{}", allowPrivate: true })
      expect(allowed).toEqual({ kind: "response", body: "{}" })
    } finally {
      server.stop(true)
    }
  })
})

describe("hook runner helpers", () => {
  test("has() reflects whether an event has any hook", () => {
    expect(HooksRunner.has(undefined, "PreToolUse")).toBe(false)
    expect(HooksRunner.has({ PreToolUse: [] }, "PreToolUse")).toBe(false)
    expect(HooksRunner.has({ PreToolUse: [{ command: "true" }] }, "PreToolUse")).toBe(true)
    expect(HooksRunner.has({ PreToolUse: [{ command: "true" }] }, "PostToolUse")).toBe(false)
  })

  test("an invalid matcher warns once per hook, not on every call", async () => {
    const lines: string[] = []
    const capture = Logger.make((options) => {
      lines.push(String(Array.isArray(options.message) ? options.message[0] : options.message))
    })
    const run = (event: HooksRunner.EventName, matcher: string) =>
      // The services are not provided: the warning comes before they are needed, and the run may fail after it.
      Effect.runPromiseExit(
        HooksRunner.run({
          hooks: { [event]: [{ command: "true", matcher }] },
          event,
          payload: {},
          cwd: process.cwd(),
          toolName: "bash",
        }).pipe(Effect.provideService(Logger.CurrentLoggers, new Set([capture]))) as never,
      )
    await run("PreToolUse", "(once-only")
    await run("PreToolUse", "(once-only")
    await run("PostToolUse", "[once-only")
    expect(lines.filter((line) => line.includes("not a valid regular expression")).length).toBe(2)
  })
  const runHere = (command: string, lines: string[] = []) => {
    const capture = Logger.make((options) => {
      if (options.logLevel === "Warn") lines.push(String(Array.isArray(options.message) ? options.message[0] : options.message))
    })
    return Effect.runPromise(
      HooksRunner.run({ hooks: { UserPromptSubmit: [{ command }] }, event: "UserPromptSubmit", payload: { prompt: "hi" }, cwd: process.cwd() }).pipe(
        Effect.provide(LayerNode.compile(AppProcess.node)),
        // The default of the system: no configured shell, and no SHELL of the program that started the tests.
        Effect.provideService(ShellSelect.Service, {
          resolve: () =>
            Effect.promise(async () => (process.platform === "win32" ? (await ShellSelect.list())[0]!.path : "/bin/sh")),
        } as never),
        Effect.provideService(Logger.CurrentLoggers, new Set([capture])),
      ),
    )
  }

  test("a hook that fails without blocking is written to the log", async () => {
    const lines: string[] = []
    const result = await runHere("exit 3", lines)
    expect(result.warnings).toHaveLength(1)
    expect(lines).toEqual([...result.warnings])
  })

  test("a hook reads its input and answers in the default shell of the system", async () => {
    const call = process.platform === "win32" ? "& " : ""
    const code = "const t = await Bun.stdin.text(); process.stdout.write('got ' + JSON.parse(t).prompt)"
    const result = await runHere(`${call}"${process.execPath}" -e "${code}"`)
    expect(result).toMatchObject({ context: ["got hi"], warnings: [] })
  })
})

describe("a PreToolUse hook that fails", () => {
  // Fake runs: a failure exit, a crash of the launch and a run that never ends.
  const runs = {
    "exit 1": Effect.succeed({ exitCode: 1, stdout: Buffer.from(""), stderr: Buffer.from("boom\nmore") }),
    crash: Effect.die(new Error("spawn failed")),
    timeout: Effect.never,
  }

  const run = (kind: keyof typeof runs, hooks: HooksRunner.HookSet) =>
    Effect.runPromise(
      HooksRunner.run({ hooks, event: "PreToolUse", payload: {}, cwd: project, toolName: "bash" }).pipe(
        Effect.provideService(AppProcess.Service, { run: () => runs[kind] } as never),
        Effect.provideService(ShellSelect.Service, { resolve: () => Effect.succeed("/bin/sh") } as never),
      ),
    )

  test.each([
    ["exit 1", 'PreToolUse hook "guard" exited with code 1: boom'],
    ["crash", 'PreToolUse hook "guard" could not start'],
    ["timeout", 'PreToolUse hook "guard" timed out'],
  ] as const)("%s: goes on with one line by default, blocks with failClosed", async (kind, line) => {
    const open = await run(kind, { PreToolUse: [{ command: "guard", timeoutMs: 20 }] })
    expect(open.blocked).toBeUndefined()
    expect(open.warnings).toEqual([line])

    const closed = await run(kind, { PreToolUse: [{ command: "guard", timeoutMs: 20, failClosed: true }] })
    expect(closed.blocked).toBe(`${line}; the hook has failClosed set, so it blocks.`)
  })

  test("a project cannot switch failClosed off for a hook from the user's own settings", async () => {
    const set = HookSources.hookSet(
      [
        doc(global, { preToolUse: [{ command: "guard", failClosed: true }] }),
        doc(project, { preToolUse: [{ command: "guard", failClosed: false }] }),
      ],
      global,
      true,
    )
    expect((await run("exit 1", set)).blocked).toContain("failClosed set")
  })
})
