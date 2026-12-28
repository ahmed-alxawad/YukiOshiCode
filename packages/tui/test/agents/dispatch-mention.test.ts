import { describe, expect, test } from "bun:test"
import { runAgentPrompt, type AgentCommandContext } from "../../src/agents/dispatch"
import { parseAgentPrompt } from "../../src/agents/prefix"

function fakeContext(jobs: unknown[]) {
  const calls: { name: string; args: unknown }[] = []
  const notices: unknown[] = []
  const context = {
    session: {
      client: async () => ({
        call: async (name: string, args: unknown) => {
          calls.push({ name, args })
          if (name === "job.get")
            return (jobs as { id: string }[]).find((job) => job.id === (args as { job: string }).job) ?? {}
          if (name === "job.list") return jobs
          return {}
        },
      }),
    },
    ui: { notify: (notice: unknown) => notices.push(notice), jobs() {}, open() {}, usage() {}, plan() {} },
    // A setup read is a failure here: an `@name` that names no job must not need the agents to be on.
    setup: async () => {
      throw new Error("setup must not be read for a message")
    },
    attachments: false,
  } as unknown as AgentCommandContext
  return { context, calls, notices }
}

describe("@name messages in the dispatcher", () => {
  test("text that names no job goes to the model, and the agents are not read", async () => {
    const { context, calls } = fakeContext([])
    const prompt = parseAgentPrompt("@app.tsx explain")!
    expect(await runAgentPrompt(prompt, context)).toBe("none")
    expect(calls.map((call) => call.name)).toEqual(["job.list", "job.get"])
  })

  test("text that names a running job is sent to that job only", async () => {
    const { context, calls } = fakeContext([{ id: "job-7", state: "working", agent: "claude" }])
    const prompt = parseAgentPrompt("@job-7 use the other branch")!
    const policy = { mode: "manual" }
    const withSetup = { ...context, setup: async () => ({ enabled: true, policy }) } as unknown as AgentCommandContext
    expect(await runAgentPrompt(prompt, withSetup)).toBe("used")
    expect(calls.find((call) => call.name === "job.send")?.args).toEqual({
      job: "job-7",
      text: "use the other branch",
      mode: "steer",
      policy,
    })
  })

  test("text that names an ended job is kept, not sent to the model", async () => {
    const { context, calls } = fakeContext([{ id: "job-8", state: "done", agent: "codex" }])
    expect(await runAgentPrompt(parseAgentPrompt("@job-8 again")!, context)).toBe("kept")
    expect(calls.some((call) => call.name === "job.send")).toBe(false)
  })

  test("a message with attachments is kept, so they are not dropped", async () => {
    const { context, calls } = fakeContext([{ id: "job-9", state: "working", agent: "claude" }])
    const withFiles = { ...context, attachments: true } as unknown as AgentCommandContext
    expect(await runAgentPrompt(parseAgentPrompt("@job-9 see this")!, withFiles)).toBe("kept")
    expect(calls.some((call) => call.name === "job.send")).toBe(false)
  })
})
