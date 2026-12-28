import { describe, expect, test } from "bun:test"
import { plain, renderJob, renderResult, requestFiles } from "../../src/background-agents/format"

const base = { id: "r1", kind: "permission" as const, title: "Run a shell command", detail: null, action: "shell" as const }

describe("requests in the text for people", () => {
  test("the target is the one file when the backend sent no list", () => {
    expect(requestFiles({ ...base, target: "a.txt", targets: undefined })).toEqual(["a.txt"])
    expect(requestFiles({ ...base, target: "a.txt", targets: null })).toEqual(["a.txt"])
  })

  test("the complete list replaces the target, and an empty list names nothing", () => {
    expect(requestFiles({ ...base, target: "a.txt", targets: ["a.txt", "b.txt", "c/d.txt"] })).toEqual([
      "a.txt",
      "b.txt",
      "c/d.txt",
    ])
    expect(requestFiles({ ...base, target: null, targets: [] })).toEqual([])
  })

  test("renderJob lists every file of a waiting request", () => {
    const text = renderJob({
      id: "j1",
      agent: "claude",
      state: "waiting",
      title: null,
      error: null,
      requests: [{ ...base, target: "a.txt", targets: ["a.txt", "b.txt", "c/d.txt"] }],
    } as never)
    expect(text).toContain("needs an answer: Run a shell command (request r1)")
    for (const file of ["a.txt", "b.txt", "c/d.txt"]) expect(text).toContain(`    ${file}`)
  })
})

describe("the network level of a job", () => {
  test("a job held by the quota says when it goes on, other states keep the backend name", () => {
    const job = { id: "j2", agent: "codex", state: "held", title: null, requests: [], error: null }
    expect(renderJob(job as never)).toContain("j2  codex  held until the quota resets")
    expect(renderJob({ ...job, state: "working" } as never)).toContain("j2  codex  working")
  })

  test("full is named as the user's own choice, and an unreported level is not shown", () => {
    const job = { id: "job-1", agent: "claude", state: "idle", title: null, requests: [], error: null }
    expect(renderJob({ ...job, network: "full" } as never)).toContain("network: full (everything it can reach, your own choice)")
    expect(renderJob(job as never)).not.toContain("network:")
  })
})

describe("text from an agent is shown without control characters", () => {
  test("escape and C1 control characters are made visible, newline and tab stay", () => {
    const text = plain("ok\u001b]52;c;ZWNobyBwd25lZA==\u0007 done\u009b2J\r\n\tnext\u007f")
    expect(text).not.toMatch(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/)
    expect(text).toBe("ok\\x1b]52;c;ZWNobyBwd25lZA==\\x07 done\\x9b2J\\x0d\n\tnext\\x7f")
  })

  test("a job title, a request and a result are cleaned before they reach the terminal", () => {
    const job = renderJob({
      id: "j1",
      agent: "claude",
      state: "waiting",
      title: "\u001b[2Jtitle",
      error: null,
      requests: [{ ...base, title: "\u001b[31mask", target: "a\u0007.txt", targets: null }],
    } as never)
    expect(job).not.toContain("\u001b")
    expect(job).not.toContain("\u0007")
    const result = renderResult({ job: "j1", state: "done", text: "\u001b]0;x\u0007hi", error: "\u009bbad", files: [] } as never)
    expect(result).not.toMatch(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/)
  })

  test("the files of a result are the ones the agent reported editing, not every change", () => {
    const result = renderResult({ job: "j1", state: "done", text: "done", error: null, files: [{ kind: "edit", path: "a.ts" }] } as never)
    expect(result).toContain("Files the agent reported editing:")
    expect(result).toContain("edit a.ts")
    expect(renderResult({ job: "j1", state: "done", text: "done", error: null, files: [] } as never)).not.toContain("Files")
  })
})
