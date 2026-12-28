/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { RGBA } from "@opentui/core"
import { testRender } from "@opentui/solid"
import type { Plugin } from "@yukioshi/plugin/tui"
import { SidebarFiles, sessionPromptRange } from "../../src/feature-plugins/sidebar/files"

const color = RGBA.fromInts(200, 200, 200)

function context(options: { diffs?: Array<{ file: string; additions: number; deletions: number }>; calls?: unknown[] }) {
  return {
    theme: { text: { base: color, muted: color }, diff: { text: { added: color, removed: color } } },
    data: {
      session: {
        message: {
          list: () => [
            { id: "p1", type: "user" },
            { id: "a1", type: "assistant", time: { completed: 1 } },
            { id: "p2", type: "user" },
            { id: "a2", type: "assistant", time: { completed: 2 } },
          ],
        },
      },
    },
    client: {
      session: {
        diff: async (input: unknown) => {
          options.calls?.push(input)
          return (options.diffs ?? []).map((item) => ({ ...item, patch: "", status: "modified" }))
        },
      },
    },
  } as unknown as Plugin.Context
}

async function frameWith(text: string, ctx: Plugin.Context) {
  const app = await testRender(() => <SidebarFiles context={ctx} sessionID="session" />, { width: 42, height: 8 })
  try {
    for (let i = 0; i < 20 && !app.captureCharFrame().includes(text); i++) {
      await new Promise((resolve) => setTimeout(resolve, 10))
      await app.renderOnce()
    }
    return app.captureCharFrame()
  } finally {
    app.renderer.destroy()
  }
}

test("sessionPromptRange spans from the first prompt to the last", () => {
  expect(
    sessionPromptRange([
      { id: "p1", type: "user" },
      { id: "a1", type: "assistant" },
      { id: "p2", type: "user" },
    ]),
  ).toEqual({ from: "p1", to: "p2" })
  expect(sessionPromptRange([{ id: "a1", type: "assistant" }])).toBeUndefined()
})

test("sidebar lists the files the session changed with their counts", async () => {
  const calls: unknown[] = []
  const frame = await frameWith(
    "Modified Files",
    context({
      calls,
      diffs: [
        { file: "src/app.ts", additions: 3, deletions: 1 },
        { file: "README.md", additions: 0, deletions: 2 },
      ],
    }),
  )
  expect(frame).toContain("Modified Files")
  expect(frame).toContain("src/app.ts")
  expect(frame).toContain("+3")
  expect(frame).toContain("README.md")
  expect(calls[0]).toEqual({ sessionID: "session", from: "p1", to: "p2", context: 0 })
})

test("sidebar stays hidden when the session changed no files", async () => {
  const frame = await frameWith("Modified Files", context({ diffs: [] }))
  expect(frame).not.toContain("Modified Files")
})
