import type { JobInfo, SessionMessageInfo } from "@yukioshi/client"
import { describe, expect, test } from "bun:test"
import { jobLabel, jobProgress, listedJobs, sessionFamily, ownedJobs, scriptLabel, subagentElapsed, subagentRowModel } from "../../src/util/session"
import { Locale } from "../../src/util/locale"

describe("util.session", () => {
  test("flattens nested subagents from any session in the family", () => {
    const sessions = [
      { id: "root" },
      { id: "child-a", parentID: "root" },
      { id: "grandchild-a", parentID: "child-a" },
      { id: "great-grandchild-a", parentID: "grandchild-a" },
      { id: "grandchild-a2", parentID: "child-a" },
      { id: "child-b", parentID: "root" },
      { id: "grandchild-b", parentID: "child-b" },
    ]

    expect(sessionFamily(sessions, "great-grandchild-a")).toEqual([
      { session: sessions[1], prefix: "" },
      { session: sessions[2], prefix: "├─ " },
      { session: sessions[3], prefix: "│  └─ " },
      { session: sessions[4], prefix: "└─ " },
      { session: sessions[5], prefix: "" },
      { session: sessions[6], prefix: "└─ " },
    ])
  })
})

test("ownedJobs follows a subagent job to its child when the child's parent is not loaded", () => {
  const parents: Record<string, string> = { child: "session" }
  const jobs: JobInfo[] = [
    { kind: "codemode", id: "cm_grandchild", sessionID: "grandchild", status: "running", time: { started: 1 } },
    {
      kind: "subagent",
      id: "sub_nested",
      sessionID: "child",
      childSessionID: "grandchild",
      agent: "general",
      description: "Nested",
      status: "running",
      time: { started: 1 },
    },
  ]
  expect(ownedJobs(jobs, "child", (id) => parents[id]).map((job) => job.id)).toEqual(["sub_nested"])
  expect(ownedJobs(jobs, "session", (id) => parents[id]).map((job) => job.id)).toEqual(["sub_nested"])
  expect(ownedJobs(jobs, "grandchild", (id) => parents[id]).map((job) => job.id)).toEqual([
    "cm_grandchild",
    "sub_nested",
  ])
})

test("scriptLabel names a script by its first line of code, then its title", () => {
  const job: JobInfo = { kind: "codemode", id: "cm_1", sessionID: "session", status: "running", time: { started: 1 } }
  const messages = [
    {
      id: "msg",
      type: "assistant",
      content: [
        {
          type: "tool",
          id: "part",
          name: "execute",
          state: { status: "completed", input: { code: "\n  // Build both\nawait 1" }, metadata: { jobID: "cm_1" } },
        },
      ],
    },
  ] as unknown as SessionMessageInfo[]
  expect(scriptLabel(messages, job)).toBe("// Build both")
  expect(scriptLabel([], { ...job, title: "Build" })).toBe("Build")
  expect(scriptLabel([], job)).toBe("Script")
})

test("listedJobs keeps the session's own scripts, images and videos", () => {
  const jobs: JobInfo[] = [
    { kind: "codemode", id: "cm_own", sessionID: "session", status: "running", time: { started: 1 } },
    { kind: "codemode", id: "cm_child", sessionID: "child", status: "running", time: { started: 1 } },
    {
      kind: "image",
      id: "image_own",
      sessionID: "session",
      status: "running",
      time: { started: 2 },
      path: "/work/hero",
      model: "yukioshi/painter",
    },
    { kind: "video", id: "video_own", sessionID: "session", status: "running", time: { started: 3 }, path: "clip.mp4" },
    { kind: "video", id: "video_child", sessionID: "child", status: "running", time: { started: 3 }, path: "b.mp4" },
    {
      kind: "shell",
      id: "sh_own",
      sessionID: "session",
      status: "running",
      time: { started: 4 },
      shellID: "sh",
      command: "bun dev",
    },
  ]
  expect(listedJobs(jobs, "session").map((job) => job.id)).toEqual(["cm_own", "image_own", "video_own"])
})

test("jobLabel names a job's kind, its output file and the model it has", () => {
  const base = { sessionID: "session", status: "running", time: { started: 1 } } as const
  expect(
    jobLabel([], { ...base, kind: "image", id: "image_1", path: "/work/out/hero", model: "yukioshi/painter" }),
  ).toEqual({
    kind: "Image",
    title: "hero",
    detail: "yukioshi/painter",
  })
  expect(jobLabel([], { ...base, kind: "video", id: "video_1", path: "C:\\work\\out\\clip.mp4" })).toEqual({
    kind: "Video",
    title: "clip.mp4",
  })
  expect(jobLabel([], { ...base, kind: "codemode", id: "cm_1", title: "Build" })).toEqual({
    kind: "Script",
    title: "Build",
  })
})

test("jobProgress shows the share done, else the step the job names", () => {
  expect(jobProgress(undefined)).toBeUndefined()
  expect(jobProgress({})).toBeUndefined()
  expect(jobProgress({ progress: 0.42, message: "Rendering" })).toBe("42%")
  expect(jobProgress({ progress: 3, total: 12 })).toBe("25%")
  expect(jobProgress({ progress: 7, total: 5 })).toBe("100%")
  expect(jobProgress({ message: "Rendering", phase: "render" })).toBe("Rendering")
  expect(jobProgress({ phase: "finalizing" })).toBe("finalizing")
})

test("subagentRowModel names a subagent's model and variant, else its reference", () => {
  const models = [{ providerID: "opencode", id: "painter", name: "Painter" }]
  expect(subagentRowModel({ providerID: "opencode", id: "painter" }, models)).toBe("Painter")
  expect(subagentRowModel({ providerID: "opencode", id: "painter", variant: "fast" }, models)).toBe("Painter (fast)")
  expect(subagentRowModel({ providerID: "acme", id: "other" }, models)).toBe("acme/other")
  expect(subagentRowModel(undefined, models)).toBeUndefined()
})

test("subagentElapsed counts seconds under a minute, then the duration, never below zero", () => {
  expect(subagentElapsed(1_000, 1_000)).toBe("0s")
  expect(subagentElapsed(1_000, 46_000)).toBe("45s")
  expect(subagentElapsed(5_000, 1_000)).toBe("0s")
  expect(subagentElapsed(0, 125_000)).toBe(Locale.duration(125_000))
})
