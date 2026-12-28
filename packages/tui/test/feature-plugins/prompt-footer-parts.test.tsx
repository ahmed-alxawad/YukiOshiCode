/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { testRender } from "@opentui/solid"
import type { Context } from "@yukioshi/plugin/tui/context"
import { PromptFooter, promptFooterParts } from "../../src/feature-plugins/prompt/footer"

function footerContext() {
  return {
    location: { directory: "/workspace" },
    theme: { text: { base: undefined, muted: undefined } },
    keymap: {
      shortcuts: (id: string) => (id === "command.palette.show" ? ["ctrl+p"] : []),
      dispatch: () => {},
    },
    client: { rpc: () => ({ get: () => Promise.resolve(null), events: { on: () => () => {} } }) },
    data: {
      on: () => () => {},
      session: {
        family: () => ["session"],
        status: () => "idle",
        get: () => ({ id: "session", location: { directory: "/workspace" } }),
        cost: () => 1,
        message: { list: () => [] },
      },
      job: { list: () => [] },
      shell: { list: () => [] },
      location: { model: { list: () => [] } },
    },
  } as unknown as Context
}

test("prompt footer hides the cost when prompt.footer.cost is off, keeping the command hint", async () => {
  const app = await testRender(
    () => <PromptFooter context={footerContext()} sessionID="session" mode="normal" showDetails={true} parts={{ cost: false }} />,
    { width: 80, height: 2 },
  )
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).not.toContain("$1.00")
    expect(app.captureCharFrame()).toContain("ctrl+p commands")
  } finally {
    app.renderer.destroy()
  }
})

test("prompt footer shows the cost by default and shows the usage left when quota is set", async () => {
  expect(promptFooterParts(undefined)).toEqual({ context: true, cost: true })
  const app = await testRender(
    () => <PromptFooter context={footerContext()} sessionID="session" mode="normal" showDetails={true} quota="$12.40 left" />,
    { width: 80, height: 2 },
  )
  try {
    await app.renderOnce()
    expect(app.captureCharFrame()).toContain("$1.00")
    expect(app.captureCharFrame()).toContain("$12.40 left")
  } finally {
    app.renderer.destroy()
  }
})
