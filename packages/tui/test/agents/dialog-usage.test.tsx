/** @jsxImportSource @opentui/solid */
import { expect, test } from "bun:test"
import { testRender } from "@opentui/solid"
import { onMount } from "solid-js"
import type { UsageReport } from "@yukioshi/agents/types"
import { ConfigProvider } from "../../src/config"
import { Keymap } from "../../src/context/keymap"
import { ThemeProvider } from "../../src/context/theme"
import { DialogProvider, useDialog } from "../../src/ui/dialog"
import { ToastProvider } from "../../src/ui/toast"
import { DialogAgentUsage } from "../../src/agents/dialog-usage"
import { emptyThemeSource } from "../fixture/fixture"
import { TestTuiContexts } from "../fixture/tui-environment"
import { createTuiResolvedConfig } from "../fixture/tui-runtime"

const now = Date.UTC(2026, 11, 26, 12, 0)

const reports: UsageReport[] = [
  {
    agent: "claude",
    fetched: now,
    source: "fake usage file",
    note: null,
    windows: [{ name: "5 hours", percent_left: 62.4, resets_at: null, minutes: 300, model: null }],
  },
]

test("the usage dialog lists the windows of fake reports", async () => {
  function Open() {
    const dialog = useDialog()
    onMount(() => dialog.replace(() => <DialogAgentUsage reports={reports} />))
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
    { width: 80, height: 20 },
  )
  try {
    // The list fills in after the dialog mounts; render until its rows are on screen.
    for (let i = 0; i < 20 && !app.captureCharFrame().includes("62% left"); i++) {
      await Bun.sleep(10)
      await app.renderOnce()
    }
    const frame = app.captureCharFrame()
    expect(frame).toContain("Agent usage")
    expect(frame).toContain("5 hours: 62% left, reset time unknown")
    expect(frame).toMatchSnapshot()
  } finally {
    app.renderer.destroy()
  }
})
