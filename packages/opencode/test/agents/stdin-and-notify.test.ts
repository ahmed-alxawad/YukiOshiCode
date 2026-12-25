import { describe, expect, test } from "bun:test"
import { Effect } from "effect"
import { runStdin } from "../../src/agents/stdin"
import { noticeFor } from "../../src/agents/notify"
import { toRequest } from "../../src/agents/command"
import { AgentsTool, Parameters } from "../../src/agents/tool"
import { parseSettings } from "../../src/agents/settings"
import { job, standIn } from "./stand-in"
import { Schema } from "effect"

const settings = () => {
  const parsed = parseSettings(undefined)
  if (!parsed.ok) throw new Error(parsed.message)
  return parsed.value
}

async function feed(lines: string[], client = standIn({ "agents.list": [], "job.get": job() }).client) {
  const written: Record<string, unknown>[] = []
  async function* input() {
    for (const line of lines) yield line
  }
  await runStdin(
    { client, directory: "/project", settings: settings(), policyFor: () => Effect.succeed({}) },
    input(),
    (line) => written.push(JSON.parse(line)),
  )
  return written
}

describe("agents stdin mode", () => {
  test("answers each line with its id, and a bad line does not stop the loop", async () => {
    const written = await feed([
      '{"id":"a","action":"list"}',
      "not json",
      '{"id":"b","action":"list"}',
    ])
    expect(written).toHaveLength(3)
    expect(written).toContainEqual({ id: "a", ok: true, result: [] })
    expect(written).toContainEqual({ id: "b", ok: true, result: [] })
    expect(written).toContainEqual({ id: null, ok: false, error: expect.stringContaining("Invalid JSON") })
  })

  test("a request that carries a policy is refused with the reason", async () => {
    const [answer] = await feed(['{"id":1,"action":"start","prompt":"x","policy":{"access":"full"}}'])
    expect(answer).toMatchObject({ id: 1, ok: false })
    expect(String(answer.error)).toContain("policy")
  })

  test("events are written as lines and the stream ends at the end of the input", async () => {
    const event = { seq: 1, job: "job-1", time: 0, type: "notice", level: "info", text: "hello" } as never
    const client = standIn({}, [event]).client
    const written = await feed(['{"id":"e","action":"events","jobs":["job-1"]}'], client)
    expect(written).toEqual([{ id: "e", event }])
  })
})

describe("agents notices", () => {
  test("a permission request tells the user the answer command", () => {
    const notice = noticeFor("job-1", {
      seq: 2,
      job: "job-1",
      time: 0,
      type: "request",
      id: "req-7",
      kind: "permission",
      title: "run tests",
      detail: null,
      action: "command",
      target: null,
      options: [],
    } as never)
    expect(notice?.variant).toBe("warning")
    expect(notice?.message).toContain("yukioshi agents answer job-1 req-7 allow|deny|reply")
  })

  test("a finished job is an info notice, a failed one a warning", () => {
    expect(noticeFor("job-1", { seq: 3, job: "job-1", time: 0, type: "state", state: "done" } as never)?.variant).toBe("info")
    expect(noticeFor("job-1", { seq: 3, job: "job-1", time: 0, type: "state", state: "failed" } as never)?.variant).toBe("warning")
  })

  test("routine events are not announced", () => {
    expect(noticeFor("job-1", { seq: 4, job: "job-1", time: 0, type: "state", state: "working" } as never)).toBeUndefined()
    expect(noticeFor("job-1", { seq: 5, job: "job-1", time: 0, type: "text", delta: "a" } as never)).toBeUndefined()
  })
})

describe("agents command words", () => {
  test("start joins the words into the prompt", () => {
    expect(toRequest("start", ["fix", "the", "test"], { agent: "claude" })).toEqual({
      action: "start",
      prompt: "fix the test",
      agent: "claude",
      model: undefined,
      title: undefined,
      worktree: undefined,
    })
  })

  test("answer takes the job, the request and the decision in order", () => {
    expect(toRequest("answer", ["job-1", "req-7", "allow"], { scope: "session" })).toMatchObject({
      action: "answer",
      job: "job-1",
      request: "req-7",
      decision: "allow",
      scope: "session",
    })
  })
})

describe("agents model tool", () => {
  test("the action is checked and answers are not among them", () => {
    const decode = Schema.decodeUnknownSync(Parameters)
    expect(decode({ action: "wait", jobs: ["job-1"] }).action).toBe("wait")
    expect(() => decode({ action: "answer", job: "job-1" })).toThrow()
    expect(() => decode({ action: "policy" })).toThrow()
  })

  test("the tool is defined under the name agents", () => {
    expect(AgentsTool).toBeDefined()
  })
})

describe("agents model shell", () => {
  test("a command from the model shell refuses to answer and does not reach the backend", async () => {
    const root = new URL("../..", import.meta.url).pathname
    const proc = Bun.spawn([process.execPath, "run", "src/main.ts", "agents", "answer", "job-1", "req-1", "allow"], {
      cwd: root,
      env: { ...process.env, YUKIOSHI_MODEL_SHELL: "1" },
      stdout: "pipe",
      stderr: "pipe",
    })
    try {
      const [stderr, code] = await Promise.all([new Response(proc.stderr).text(), proc.exited])
      expect(code).not.toBe(0)
      expect(stderr).toContain("cannot be started, messaged, answered or resumed")
    } finally {
      proc.kill()
    }
  }, 60_000)
})
