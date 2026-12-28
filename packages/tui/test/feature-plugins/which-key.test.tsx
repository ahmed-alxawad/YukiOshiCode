/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { RGBA } from "@opentui/core"
import { testRender } from "@opentui/solid"
import type { Plugin } from "@yukioshi/plugin/tui"
import { WhichKeyPanel } from "../../src/feature-plugins/system/which-key"

const color = RGBA.fromInts(200, 200, 200)

function context(options: { enabled: boolean; pending: boolean }) {
  return {
    theme: { text: { base: color, muted: color }, background: { raised: { high: color } } },
    storage: {
      store: (_key: string, input: { initial: object }) => [{ ...input.initial, enabled: options.enabled }, () => {}],
    },
    keymap: {
      layer: () => {},
      pending: () => (options.pending ? [{ key: "ctrl+x" }] : []),
      active: () =>
        options.pending
          ? [
              { key: "n", title: "New session", continues: false },
              { key: "m", title: "Models", continues: true },
            ]
          : [],
    },
    ui: { dialog: { clear: () => {} } },
  } as unknown as Plugin.Context
}

async function frame(ctx: Plugin.Context) {
  const app = await testRender(() => <WhichKeyPanel context={ctx} />, { width: 60, height: 6 })
  try {
    await app.renderOnce()
    return app.captureCharFrame()
  } finally {
    app.renderer.destroy()
  }
}

test("which-key lists the keys that finish a pending sequence when it is shown", async () => {
  const text = await frame(context({ enabled: true, pending: true }))
  expect(text).toContain("New session")
  expect(text).toContain("Models")
})

test("which-key stays hidden when it is off or nothing is pending", async () => {
  expect(await frame(context({ enabled: false, pending: true }))).not.toContain("New session")
  expect(await frame(context({ enabled: true, pending: false }))).not.toContain("New session")
})
