import { describe, expect } from "bun:test"
import { Effect } from "effect"
import fs from "node:fs"
import path from "node:path"
import { cliIt } from "../lib/cli-process"
import { reply } from "../lib/llm-server"
import { config, requestText, runtimeEnv, waitFor } from "./helpers"

const unix = process.platform === "win32" ? describe.skip : describe

unix("a session whose process was killed with SIGKILL", () => {
  cliIt.live(
    "opens again, shows the interrupted turn as ended, and answers a new prompt",
    ({ home, llm, yukioshi }) =>
      Effect.gen(function* () {
        const started = path.join(home, "started")
        yield* llm.push(
          reply().tool("bash", { command: `echo $$ > ${started}; exec sleep 60`, description: "wait", timeout: 600_000 }),
        )
        const options = { cwd: home, env: { ...runtimeEnv(home), YUKIOSHI_CONFIG_CONTENT: config(llm.url) } }
        const proc = yield* yukioshi.startRun("start the long command", {
          ...options,
          extraArgs: ["--standalone", "--dangerously-skip-permissions"],
        })
        yield* Effect.promise(() => waitFor(() => fs.existsSync(started) && fs.readFileSync(started, "utf8").trim() !== "", "the command to start", 30_000))
        // Kill the process the hard way: no handler can run.
        proc.kill()
        yield* proc.result
        // The shell's sleep ends by itself. Its `$$` is a number of the sandbox, not one to signal from here.

        const listed = yield* yukioshi.spawn(["session", "list", "--format", "json"], options)
        expect({ code: listed.exitCode, out: listed.stdout, err: listed.stderr }).toMatchObject({ code: 0 })
        const sessions = JSON.parse(listed.stdout) as { id: string }[]
        expect(sessions.length).toBe(1)
        const id = sessions[0]!.id

        yield* llm.pushMatch((hit) => requestText(hit.body).includes("are you back"), reply().text("recovered").stop())
        const again = yield* yukioshi.run("are you back", { ...options, extraArgs: ["--standalone", "--session", id] })
        expect(again.exitCode).toBe(0)
        expect(again.stdout).toContain("recovered")

        const exported = yield* yukioshi.spawn(["session", "export", id, "--standalone"], options)
        const data = JSON.parse(exported.stdout) as {
          messages: {
            type: string
            time: { completed?: number }
            content?: { type: string; state?: { status: string } }[]
          }[]
        }
        const interrupted = data.messages.find((message) => message.type === "assistant")!
        // The killed run's private server sees its pipe close and cancels the turn: the step ends, its tool call failed.
        expect(interrupted.time.completed).toBeDefined()
        const tool = interrupted.content?.find((part) => part.type === "tool")
        expect(tool?.state?.status).toBe("error")
      }),
    120_000,
  )
})
