import { describe, expect, test } from "bun:test"
import { answerChoices, jobActions, jobOptions, jobsToStop, mentionTarget, sendModeFor, stopAllMessage, subagentsToStop } from "../../src/agents/jobs-model"
import { usageOptions } from "../../src/agents/usage-options"

const NOW = Date.UTC(2026, 11, 25, 12, 0)

describe("jobs dialog model", () => {
  test("a finished job can be read and opened, and nothing else", () => {
    expect(jobActions({ state: "done" }).map((item) => item.action)).toEqual(["read", "rename", "open"])
    expect(jobActions({ state: "failed" }).map((item) => item.action)).toEqual(["read", "rename", "open"])
  })

  test("a running job can take a message, be stopped, and be opened", () => {
    expect(jobActions({ state: "working" }).map((item) => item.action)).toEqual(["read", "send", "rename", "stop", "open"])
  })

  test("a job that waits for an answer offers the answer first of its kind", () => {
    expect(jobActions({ state: "waiting" }).map((item) => item.action)).toEqual([
      "read",
      "send",
      "answer",
      "rename",
      "stop",
      "open",
    ])
  })

  test("a message to a running turn is steered, any other is the next turn", () => {
    expect(sendModeFor("working")).toBe("steer")
    expect(sendModeFor("idle")).toBe("queue")
    expect(sendModeFor("held")).toBe("queue")
  })

  test("a permission request offers once, for the session, or deny", () => {
    const choices = answerChoices({ id: "r1", kind: "permission", title: "Run tests", options: [] } as any)
    expect(choices.map((choice) => choice.title)).toEqual(["Allow once", "Allow for this session", "Deny"])
    expect(choices[1]!.answer).toEqual({ decision: "allow", scope: "session", option: null, text: null })
    expect(choices[2]!.answer).toEqual({ decision: "deny", scope: "once", option: null, text: null })
  })

  test("a question offers its options and a free reply", () => {
    const choices = answerChoices({
      id: "q1",
      kind: "question",
      title: "Which file?",
      options: [{ id: "a", label: "a.ts" }],
    } as any)
    expect(choices.map((choice) => choice.title)).toEqual(["a.ts", "Type a reply"])
    expect(choices[0]!.answer).toEqual({ decision: "reply", scope: "once", option: "a", text: null })
    expect(choices[1]!.answer).toBe("text")
  })

  test("the list shows the title, the id and the state, with the reset time when held", () => {
    const options = jobOptions(
      [
        { id: "j1", agent: "claude", title: "Fix tests", state: "working" },
        { id: "j2", agent: "codex", title: undefined, state: "held", held_until: NOW + 90 * 60_000 },
      ] as any,
      NOW,
    )
    expect(options.map((option) => [option.title, option.description])).toEqual([
      ["Fix tests", "j1 · working"],
      ["Codex job", "j2 · held until the quota resets, resets in 1h 30m"],
    ])
  })

  test("the row names the protection a job runs with, when the backend reports it", () => {
    const options = jobOptions(
      [
        { id: "j1", agent: "claude", state: "working", isolation: "docker" },
        { id: "j2", agent: "claude", state: "working" },
      ] as any,
      NOW,
    )
    expect(options.map((option) => option.description)).toEqual(["j1 · working · protection docker", "j2 · working"])
  })

  test("the job id is searchable: the list shows it, so typing it in the filter finds the job", () => {
    const [option] = jobOptions([{ id: "job-1a2b-1", agent: "claude", title: "Fix tests", state: "idle" }] as any, NOW)
    expect(option!.searchText).toBe("job-1a2b-1")
  })
})

describe("usage dialog options", () => {
  test("one row per quota window, grouped by agent, and one row when there are no numbers", () => {
    const options = usageOptions(
      [
        {
          agent: "claude",
          fetched: NOW,
          source: "the status line",
          note: null,
          windows: [{ name: "5 hours", percent_left: 40, resets_at: NOW + 60 * 60_000, minutes: 300, model: null }],
        },
        { agent: "antigravity", fetched: NOW, source: "agy usage", note: null, windows: [] },
      ] as any,
      NOW,
    )
    expect(options.map((option) => [option.category, option.title])).toEqual([
      ["Claude Code", "5 hours: 40% left, resets in 1h 0m"],
      ["Antigravity", "No quota numbers reported"],
    ])
    expect(options[0]!.description).toBe("Claude Code: from the status line")
  })
})

describe("stop all agent jobs", () => {
  test("stops only the jobs that have not ended, and says how many", () => {
    const jobs = [
      { id: "job-1", state: "working" as const },
      { id: "job-2", state: "done" as const },
      { id: "job-3", state: "waiting" as const },
      { id: "job-4", state: "stopped" as const },
    ]
    expect(jobsToStop(jobs)).toEqual(["job-1", "job-3"])
    expect(stopAllMessage({ jobs: 2, subagents: 0 })).toBe("2 running agent jobs will stop. Their work so far stays.")
    expect(stopAllMessage({ jobs: 1, subagents: 0 })).toBe("1 running agent job will stop. Its work so far stays.")
  })

  test("the confirmation says how many jobs and how many subagents will stop", () => {
    expect(stopAllMessage({ jobs: 2, subagents: 1 })).toBe("2 running agent jobs and 1 running subagent will stop. Their work so far stays.")
    expect(stopAllMessage({ jobs: 0, subagents: 3 })).toBe("3 running subagents will stop. Their work so far stays.")
    expect(stopAllMessage({ jobs: 0, subagents: 1 })).toBe("1 running subagent will stop. Its work so far stays.")
  })

  test("stops the running subagents of the session at any depth, and no other session", () => {
    const sessions = [
      { id: "main", parentID: null, status: "running" },
      { id: "child-running", parentID: "main", status: "running" },
      { id: "child-idle", parentID: "main", status: "idle" },
      { id: "grandchild-running", parentID: "child-idle", status: "running" },
      { id: "other-root-child", parentID: "elsewhere", status: "running" },
      { id: "elsewhere", parentID: null, status: "running" },
    ]
    expect(subagentsToStop(sessions, "main")).toEqual(["child-running", "grandchild-running"])
    expect(subagentsToStop(sessions, "child-idle")).toEqual(["grandchild-running"])
    expect(subagentsToStop(sessions, "unknown")).toEqual([])
  })
})

describe("@name target", () => {
  const jobs = [
    { id: "job-1", state: "working" as const, agent: "claude" as const },
    { id: "job-2", state: "done" as const, agent: "codex" as const },
    { id: "job-3", state: "waiting" as const, agent: "claude" as const },
  ]

  test("an id names that job, and a job that ended is named as ended", () => {
    expect(mentionTarget(jobs, "job-1")).toMatchObject({ kind: "job", job: { id: "job-1" } })
    expect(mentionTarget(jobs, "job-2")).toMatchObject({ kind: "ended", job: { id: "job-2" } })
  })

  test("an agent name names its job only when exactly one running job has that agent", () => {
    expect(mentionTarget(jobs, "codex")).toEqual({ kind: "none" })
    expect(mentionTarget(jobs.slice(0, 1), "claude")).toMatchObject({ kind: "job", job: { id: "job-1" } })
    expect(mentionTarget(jobs, "claude")).toEqual({ kind: "ambiguous", count: 2 })
    expect(mentionTarget(jobs, "src")).toEqual({ kind: "none" })
  })
})
