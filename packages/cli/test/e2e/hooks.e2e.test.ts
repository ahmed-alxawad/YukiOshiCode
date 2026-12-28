import { describe, expect } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs"
import path from "node:path"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { testProviderConfig } from "../lib/test-provider"
import { globalConfig, runtimeEnv } from "./helpers"

// Without a `shell` setting hooks run in PowerShell on Windows, where cat, echo and printf are not commands and a
// quoted program path needs `&`. The running Bun is named by its full path, so the hook does not depend on PATH.
const bunCommand = (code: string) => `& "${process.execPath}" -e "${code}"`
// These tests choose no shell, so that the hooks run in the documented default of the system.
const defaultShell = (url: string) => JSON.stringify(testProviderConfig(url))
// Each hook appends the JSON it received on stdin as one line of the named file.
const record = (file: string) => ({
  command:
    process.platform === "win32"
      ? bunCommand(`const fs = require('fs'); const t = await Bun.stdin.text(); if (t) fs.appendFileSync(process.argv[1], t.trim() + '\\n')`) + ` "${file}"`
      : `cat >> "${file}"; echo >> "${file}"`,
})
// The debug log tells which hooks ran and how they ended.
const hookEnv = (home: string) => ({ ...runtimeEnv(home), YUKIOSHI_LOG_LEVEL: "DEBUG" })
const lines = (file: string) =>
  fs.existsSync(file)
    ? fs
        .readFileSync(file, "utf8")
        .split("\n")
        .filter((line) => line.trim())
        .map((line) => JSON.parse(line) as Record<string, unknown>)
    : []

// A hook that leaves nothing behind says why only in what the run printed.
const recorded = (file: string, run: { stdout: string; stderr: string }) => {
  const found = lines(file)
  if (found.length === 0) throw new Error(`no hook wrote ${path.basename(file)}\n${run.stdout}\n${run.stderr}`)
  return found
}

describe("hooks", () => {
  cliIt.live("adds UserPromptSubmit hook output to the real model request", ({ home, llm, yukioshi }) => Effect.gen(function* () {
    const printed = process.platform === "win32" ? bunCommand("process.stdout.write('e2e-hook')") : "printf e2e-hook"
    globalConfig(home, { hooks: { userPromptSubmit: [{ command: printed }] } })
    yield* llm.text("hooked")
    const result = yield* yukioshi.run("hello", { printLogs: true, env: { ...hookEnv(home), YUKIOSHI_CONFIG_CONTENT: defaultShell(llm.url) } })
    yukioshi.expectExit(result, 0)
    const sent = JSON.stringify(yield* llm.inputs).includes("e2e-hook")
    expect({ sent, printed: result.stderr }).toMatchObject({ sent: true })
  }), 300_000)
  cliIt.live(
    "stop runs for the session you started, and subagentStop for its subagents",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const stops = path.join(home, "stop.log")
        const subagentStops = path.join(home, "subagent-stop.log")
        const subagentStarts = path.join(home, "subagent-start.log")
        globalConfig(home, {
          hooks: { stop: [record(stops)], subagentStart: [record(subagentStarts)], subagentStop: [record(subagentStops)] },
        })
        yield* llm.push(
          reply().tool("task", { description: "look around", prompt: "look around", subagent_type: "general" }),
          reply().text("looked around").stop(),
          reply().text("done").stop(),
        )
        const result = yield* yukioshi.run("check the project", {
          cwd: home,
          env: { ...hookEnv(home), YUKIOSHI_CONFIG_CONTENT: defaultShell(llm.url) },
          printLogs: true,
          extraArgs: ["--dangerously-skip-permissions"],
        })
        yukioshi.expectExit(result, 0)
        const stop = recorded(stops, result)
        const subagent = recorded(subagentStops, result)
        expect(stop).toHaveLength(1)
        expect(stop[0]).toMatchObject({ hook_event_name: "Stop" })
        expect(stop[0]).not.toHaveProperty("parent_session_id")
        const starts = lines(subagentStarts)
        expect(starts).toHaveLength(1)
        expect(starts[0]).toMatchObject({
          hook_event_name: "SubagentStart",
          agent_name: "general",
          description: "look around",
          parent_session_id: stop[0]!.session_id,
          session_id: subagent[0]!.session_id,
        })
        expect(subagent).toHaveLength(1)
        expect(subagent[0]).toMatchObject({ hook_event_name: "SubagentStop", parent_session_id: stop[0]!.session_id })
      }),
    300_000,
  )

  cliIt.live(
    "preCompact runs before a long conversation is compacted",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const compacts = path.join(home, "compact.log")
        globalConfig(home, { hooks: { preCompact: [record(compacts)] } })
        fs.writeFileSync(path.join(home, "notes.txt"), "notes\n")
        // A turn that used nearly all of the 100k context makes the next step compact first.
        yield* llm.push(reply().tool("read", { filePath: path.join(home, "notes.txt") }).usage({ input: 95_000, output: 10 }))
        // The compaction request answers with a summary that uses the template's heading, then the turn ends.
        yield* llm.text("## Objective\nread the notes")
        yield* llm.text("done")
        const result = yield* yukioshi.run("read the notes", {
          cwd: home,
          // The test harness turns automatic compaction off; this test needs it.
          env: { ...hookEnv(home), YUKIOSHI_CONFIG_CONTENT: defaultShell(llm.url), YUKIOSHI_DISABLE_AUTOCOMPACT: "0" },
          printLogs: true,
          extraArgs: ["--dangerously-skip-permissions"],
        })
        yukioshi.expectExit(result, 0)
        const compact = recorded(compacts, result)
        expect(compact.length).toBeGreaterThanOrEqual(1)
        expect(compact[0]).toMatchObject({ hook_event_name: "PreCompact" })
        expect(typeof compact[0]!.session_id).toBe("string")
      }),
    300_000,
  )

  cliIt.live(
    "preCompact says it was triggered automatically",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const compacts = path.join(home, "compact.log")
        globalConfig(home, { hooks: { preCompact: [record(compacts)] } })
        fs.writeFileSync(path.join(home, "notes.txt"), "notes\n")
        // A turn that used nearly all of the 100k context makes the next step compact first.
        yield* llm.push(reply().tool("read", { filePath: path.join(home, "notes.txt") }).usage({ input: 95_000, output: 10 }))
        // The compaction request answers with a summary that uses the template's heading, then the turn ends.
        yield* llm.text("## Objective\nread the notes")
        yield* llm.text("done")
        const result = yield* yukioshi.run("read the notes", {
          cwd: home,
          // The test harness turns automatic compaction off; this test needs it.
          env: { ...hookEnv(home), YUKIOSHI_CONFIG_CONTENT: defaultShell(llm.url), YUKIOSHI_DISABLE_AUTOCOMPACT: "0" },
          printLogs: true,
          extraArgs: ["--dangerously-skip-permissions"],
        })
        yukioshi.expectExit(result, 0)
        const compact = recorded(compacts, result)
        expect(compact.length).toBeGreaterThanOrEqual(1)
        expect(compact[0]).toMatchObject({ hook_event_name: "PreCompact", trigger: "auto" })
      }),
    300_000,
  )
})
