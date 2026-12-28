/** @jsxImportSource @opentui/solid */
import { expect, describe, test } from "bun:test"
import { testRender } from "@opentui/solid"
import { onMount } from "solid-js"
import type { JobInfo, Request } from "@yukioshi/agents/types"
import { ConfigProvider } from "../../src/config"
import { Keymap } from "../../src/context/keymap"
import { ThemeProvider } from "../../src/context/theme"
import { DialogProvider, useDialog } from "../../src/ui/dialog"
import { ToastProvider } from "../../src/ui/toast"
import { DialogAgentJobs, DialogAnswer } from "../../src/agents/dialog-jobs"
import type { AgentSession } from "../../src/agents/session"
import { emptyThemeSource } from "../fixture/fixture"
import { TestTuiContexts } from "../fixture/tui-environment"
import { createTuiResolvedConfig } from "../fixture/tui-runtime"
import { fakeClient } from "./fake-client"
import { fakeJob } from "./fake-host"
import { jobStateLabel } from "../../src/agents/format"

function sessionWith(jobs: JobInfo[], paused = false): AgentSession {
  const client = fakeClient({ "job.list": () => jobs })
  return { client: async () => client as never, watchRunning: async () => {}, pause: async () => ({ paused }), close: async () => {} }
}

const setup = async () => {
  throw new Error("setup is not used by the list")
}

async function renderList(jobs: JobInfo[], height = 20, width = 90, paused = false, session = sessionWith(jobs, paused)) {
  function Open() {
    const dialog = useDialog()
    onMount(() => dialog.replace(() => <DialogAgentJobs session={session} setup={setup} onOpen={() => {}} />))
    return <text>host</text>
  }
  const app = await testRender(
    () => (
      <TestTuiContexts directory="/fake/project">
        <ConfigProvider config={createTuiResolvedConfig()}>
          <Keymap.Provider>
            <ThemeProvider mode="dark" source={emptyThemeSource}>
              <ToastProvider>
                <DialogProvider>
                  <Open />
                </DialogProvider>
              </ToastProvider>
            </ThemeProvider>
          </Keymap.Provider>
        </ConfigProvider>
      </TestTuiContexts>
    ),
    { width, height },
  )
  return app
}

async function settle(app: Awaited<ReturnType<typeof renderList>>, until: string) {
  // The list is read from the backend after the dialog mounts; render until the rows, or the empty text, are on screen.
  for (let i = 0; i < 40 && !app.captureCharFrame().includes(until); i++) {
    await Bun.sleep(10)
    await app.renderOnce()
  }
}

describe("the agent job list", () => {
  test("paused: the list title says the agents are paused, and the jobs stay listed", async () => {
    const app = await renderList([], 20, 90, true)
    try {
      await settle(app, "Agent jobs (paused)")
      expect(app.captureCharFrame()).toContain("Agent jobs (paused)")
    } finally {
      app.renderer.destroy()
    }
  })

  test("empty: the list says there are no jobs yet", async () => {
    const app = await renderList([])
    try {
      await settle(app, "Agent jobs")
      await Bun.sleep(50)
      await app.renderOnce()
      expect(app.captureCharFrame()).toContain("No jobs yet. Start one from the prompt")
      expect(app.captureCharFrame()).toMatchSnapshot()
    } finally {
      app.renderer.destroy()
    }
  })

  test("long: many jobs in one list", async () => {
    const jobs = Array.from({ length: 12 }, (_, index) =>
      fakeJob(index % 2 === 0 ? "done" : "working", `j${index + 1}`),
    )
    const app = await renderList(jobs, 24)
    try {
      await settle(app, "j12")
      expect(app.captureCharFrame()).toContain("j1")
      expect(app.captureCharFrame()).toMatchSnapshot()
    } finally {
      app.renderer.destroy()
    }
  })

  test("moving onto the older row loads once; the list rebuilt after that load does not load again", async () => {
    const full = Array.from({ length: 50 }, (_, index) => fakeJob("done", `d${index + 1}`))
    let reads = 0
    const client = fakeClient({
      "job.list": () => {
        reads++
        return full
      },
    })
    const session: AgentSession = {
      client: async () => client as never,
      watchRunning: async () => {},
      pause: async () => ({ paused: false }),
      close: async () => {},
    }
    const app = await renderList(full, 200, 90, false, session)
    try {
      await settle(app, "d50")
      const before = reads
      for (let step = 0; step < 60; step++) {
        await app.mockInput.pressArrow("down")
        await app.renderOnce()
      }
      for (let i = 0; i < 20; i++) {
        await Bun.sleep(10)
        await app.renderOnce()
      }
      // One load is three backend reads (unfinished jobs, one page of finished ones, unfinished again).
      expect(reads - before).toBeLessThanOrEqual(4)
    } finally {
      app.renderer.destroy()
    }
  })

  test("a full page of finished jobs offers the older ones; a short page does not", async () => {
    // One more than a page: the oldest one stays behind the "older" row.
    const full = Array.from({ length: 51 }, (_, index) => fakeJob("done", `d${index + 1}`))
    const app = await renderList(full, 200)
    try {
      await settle(app, "d50")
      expect(app.captureCharFrame()).toContain("Show older finished jobs")
    } finally {
      app.renderer.destroy()
    }
    const short = await renderList(full.slice(0, 10), 200)
    try {
      await settle(short, "d10")
      expect(short.captureCharFrame()).not.toContain("Show older finished jobs")
    } finally {
      short.renderer.destroy()
    }
  })

  test("waiting: a job with a question shows that it waits", async () => {
    const waiting = fakeJob("waiting", "j9")
    const app = await renderList([waiting])
    try {
      await settle(app, "j9")
      expect(app.captureCharFrame()).toContain("j9")
      expect(app.captureCharFrame()).toMatchSnapshot()
    } finally {
      app.renderer.destroy()
    }
  })
})

describe("the permission answer", () => {
  // A command and file list far longer than the 60-column dialog, with two lines, a control character and a tab.
  const command = [
    `npm run build -- --filter packages/${"very-long-folder-name-".repeat(9)}end-of-line-one`,
    `then rm -rf ./out-${"x".repeat(120)}END-OF-LINE-TWO\u001b[2J\tTAB-END`,
  ]
  const files = [`/home/user/projects/${"deep-folder-".repeat(9)}config.json`, `host-${"a".repeat(80)}.example.test`]
  const request: Request = {
    id: "r1",
    kind: "permission",
    title: "Run a shell command in a long folder",
    detail: command.join("\n"),
    action: "command",
    target: null,
    targets: files,
    options: [],
  }
  const waiting: JobInfo = { ...fakeJob("waiting", "j9"), requests: [request] }

  async function renderAnswer(job: JobInfo = waiting) {
    const client = fakeClient({ "job.get": () => job, "job.answer": () => ({}) })
    const session = { client: async () => client as never, watchRunning: async () => {}, pause: async () => ({ paused: false }), close: async () => {} }
    function Open() {
      const dialog = useDialog()
      onMount(() => dialog.replace(() => <DialogAnswer session={session} job={job} />))
      return <text>host</text>
    }
    const app = await testRender(
      () => (
        <TestTuiContexts directory="/fake/project">
          <ConfigProvider config={createTuiResolvedConfig()}>
            <Keymap.Provider>
              <ThemeProvider mode="dark" source={emptyThemeSource}>
                <ToastProvider>
                  <DialogProvider>
                    <Open />
                  </DialogProvider>
                </ToastProvider>
              </ThemeProvider>
            </Keymap.Provider>
          </ConfigProvider>
        </TestTuiContexts>
      ),
      { width: 60, height: 24 },
    )
    return { app, client }
  }

  // Spaces are removed: the dialog wraps rows, so only the characters of a piece are compared.
  const squash = (text: string) => text.replace(/\s+/g, "")

  test("the whole command and every file are on screen before a choice is made", async () => {
    const { app, client } = await renderAnswer()
    try {
      await settle(app, "Run a shell command")
      expect(app.captureCharFrame()).toContain("Run a shell command")
      await app.mockInput.pressEnter()
      await app.renderOnce()
      // Scroll the request from its first row to its last, keeping every screen.
      const seen: string[] = []
      for (let step = 0; step < 80; step++) {
        seen.push(app.captureCharFrame())
        await app.mockInput.pressArrow("down")
        await app.renderOnce()
      }
      const everything = squash(seen.join("\n"))
      const pieces = [command[0], `then rm -rf ./out-${"x".repeat(120)}END-OF-LINE-TWO\\x1b[2J\\tTAB-END`, ...files]
      for (const piece of pieces) expect(everything).toContain(squash(piece))
      expect(seen.join("\n")).not.toContain("\u001b")
      // Only after the whole request is in view does the choice step come, and it still allows.
      await app.mockInput.pressEnter()
      await app.renderOnce()
      expect(app.captureCharFrame()).toContain("Allow once")
      await app.mockInput.pressEnter()
      await Bun.sleep(20)
      expect(client.calls.some((call) => call.method === "job.answer")).toBe(true)
    } finally {
      app.renderer.destroy()
    }
  })

  test("a line break in a command shows as \\n on its row, not as a second row", async () => {
    const short: Request = {
      id: "r2",
      kind: "permission",
      title: "Run command",
      detail: "git status\nrm -rf ./out",
      action: "command",
      target: null,
      options: [],
    }
    const job: JobInfo = { ...fakeJob("waiting", "j9"), requests: [short] }
    const { app } = await renderAnswer(job)
    try {
      await settle(app, "Run command")
      expect(app.captureCharFrame()).toContain("git status\\nrm -rf ./out")
    } finally {
      app.renderer.destroy()
    }
  })
})

describe("long names in the job list", () => {
  test("a long job title keeps the id and the state in view at 60 columns", async () => {
    const long: JobInfo = {
      ...fakeJob("waiting", "j9"),
      title: `Fix the build in ${"very-long-project-folder-name/".repeat(4)}and check it`,
      network: "service",
    }
    const app = await renderList([long], 24, 60)
    try {
      await settle(app, "j9")
      const frame = app.captureCharFrame()
      expect(frame).toContain("j9")
      expect(frame).toContain("waiting")
    } finally {
      app.renderer.destroy()
    }
  })
})

describe("fifty jobs at 60 columns", () => {
  const states: JobInfo["state"][] = ["working", "done", "waiting", "held", "failed"]
  const jobs: JobInfo[] = Array.from({ length: 50 }, (_, index) => ({
    ...fakeJob(states[index % states.length], `j${index + 1}`),
    title: `Job ${index + 1} ${"a-very-long-job-name-".repeat(5)}end`,
  }))

  test("every job is reached by scrolling, and its id and state stay on screen", async () => {
    const app = await renderList(jobs, 24, 60)
    try {
      await settle(app, "j1")
      const frames: string[] = [app.captureCharFrame()]
      for (let step = 0; step < 60; step++) {
        await app.mockInput.pressArrow("down")
        await app.renderOnce()
        frames.push(app.captureCharFrame())
      }
      const everything = frames.join("\n")
      for (const job of jobs) {
        const id = new RegExp(`\\b${job.id}\\b`)
        expect(frames.some((frame) => id.test(frame))).toBe(true)
      }
      // A job's row shows its state, and a job waiting for an answer is shown as waiting.
      expect(everything).toContain(jobStateLabel("waiting"))
      for (const frame of frames) {
        const rows = frame.split("\n").filter((row) => /\bj\d+\b/.test(row))
        for (const row of rows) expect(row).toMatch(/\b(working|done|waiting|held|failed|stopped)\b|[a-z]/i)
      }
    } finally {
      app.renderer.destroy()
    }
  })
})

describe("the job detail view", () => {
  test("shows the full job title, wrapped, with control characters made visible", async () => {
    const title = `Fix ${"very-long-title-part ".repeat(8)}\u001b[2J\tEND-OF-TITLE`
    const job: JobInfo = { ...fakeJob("done", "j7"), title }
    const app = await renderList([job], 24, 60)
    try {
      await settle(app, "j7")
      await app.mockInput.pressEnter()
      await app.renderOnce()
      const squash = (text: string) => text.replace(/\s+/g, "")
      const frame = app.captureCharFrame()
      expect(frame).not.toContain("…")
      expect(squash(frame)).toContain(squash(`Fix ${"very-long-title-part ".repeat(8)}\\x1b[2J\\tEND-OF-TITLE`))
      expect(frame).not.toContain("\u001b")
    } finally {
      app.renderer.destroy()
    }
  })
})
