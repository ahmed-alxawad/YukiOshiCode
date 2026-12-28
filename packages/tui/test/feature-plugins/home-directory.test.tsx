/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { RGBA } from "@opentui/core"
import { testRender } from "@opentui/solid"
import type { Plugin } from "@yukioshi/plugin/tui"
import { Directory } from "../../src/feature-plugins/home/footer"

const color = RGBA.fromInts(200, 200, 200)

function context(location: { directory: string } | undefined, branch?: string) {
  return {
    location,
    theme: { text: { base: color, muted: color } },
    ui: { format: { path: (value: string) => value } },
    data: {
      location: {
        vcs: { info: () => (branch ? { branch: { current: branch } } : undefined) },
      },
    },
  } as unknown as Plugin.Context
}

async function frame(ctx: Plugin.Context) {
  const app = await testRender(() => <Directory context={ctx} />, { width: 80, height: 2 })
  try {
    await app.renderOnce()
    return app.captureCharFrame()
  } finally {
    app.renderer.destroy()
  }
}

test("the home footer shows the directory a new session starts in, with its branch", async () => {
  const text = await frame(context({ directory: "/work/project" }, "main"))
  expect(text).toContain("project")
  expect(text).toContain("main")
})

test("the home footer shows nothing without a location", async () => {
  expect(await frame(context(undefined))).not.toContain("/")
})
