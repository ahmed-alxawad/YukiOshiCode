/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { RGBA } from "@opentui/core"
import { testRender } from "@opentui/solid"
import type { Context } from "@yukioshi/plugin/tui/context"
import { SidebarLiveUsage } from "../../src/feature-plugins/sidebar/live-usage"

function context(options: { input?: number; output?: number; cacheRead?: number; completed?: boolean }) {
  const color = RGBA.fromInts(200, 200, 200)
  return {
    theme: { text: { base: color, muted: color } },
    data: {
      session: {
        get: () => ({
          tokens: {
            input: options.input ?? 0,
            output: options.output ?? 0,
            reasoning: 0,
            cache: { read: options.cacheRead ?? 0, write: 0 },
          },
        }),
        message: {
          list: () =>
            options.completed
              ? [
                  {
                    type: "assistant",
                    time: { created: 1_000, firstToken: 2_000, completed: 12_000 },
                    tokens: { output: 500, reasoning: 0 },
                  },
                ]
              : [],
        },
      },
    },
  } as unknown as Context
}

test("sidebar omits the live block before the session has tokens", async () => {
  const app = await testRender(() => <SidebarLiveUsage context={context({})} sessionID="session" />, {
    width: 42,
    height: 8,
  })
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).not.toContain("Live")
  } finally {
    app.renderer.destroy()
  }
})

test("sidebar shows tokens in and out, cache read, and speed", async () => {
  const app = await testRender(
    () => <SidebarLiveUsage context={context({ input: 1200, output: 300, cacheRead: 800, completed: true })} sessionID="session" />,
    { width: 42, height: 8 },
  )
  try {
    await app.renderOnce()
    const frame = app.captureCharFrame()
    expect(frame).toContain("Live")
    expect(frame).toContain("in 1.2K")
    expect(frame).toContain("out 300")
    expect(frame).toContain("cache read 800")
    expect(frame).toContain("50 tok/s")
  } finally {
    app.renderer.destroy()
  }
})
