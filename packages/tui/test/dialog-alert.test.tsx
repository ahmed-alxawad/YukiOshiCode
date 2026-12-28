/** @jsxImportSource @opentui/solid */
import { testRender } from "@opentui/solid"
import { expect, test } from "bun:test"
import { ConfigProvider } from "../src/config"
import { Keymap } from "../src/context/keymap"
import { ThemeProvider } from "../src/context/theme"
import { DialogAlert } from "../src/ui/dialog-alert"
import { DialogProvider } from "../src/ui/dialog"
import { ToastProvider } from "../src/ui/toast"
import { emptyThemeSource } from "./fixture/fixture"
import { TestTuiContexts } from "./fixture/tui-environment"
import { createTuiResolvedConfig } from "./fixture/tui-runtime"

const message = Array.from({ length: 30 }, (_, index) => `rule ${String(index + 1).padStart(2, "0")}`).join("\n")

test("a long alert scrolls on a short terminal, so every line can be read and ok stays on screen", async () => {
  const app = await testRender(
    () => (
      <TestTuiContexts directory={process.cwd()} paths={{ home: process.cwd(), state: process.cwd(), worktree: process.cwd() }}>
        <ConfigProvider config={createTuiResolvedConfig()}>
          <Keymap.Provider>
            <ThemeProvider mode="dark" source={emptyThemeSource}>
              <ToastProvider>
                <DialogProvider>
                  <DialogAlert title="Permission rules" message={message} />
                </DialogProvider>
              </ToastProvider>
            </ThemeProvider>
          </Keymap.Provider>
        </ConfigProvider>
      </TestTuiContexts>
    ),
    { width: 80, height: 24, kittyKeyboard: true },
  )
  app.renderer.start()
  try {
    await app.renderOnce()
    const top = app.captureCharFrame()
    expect(top).toContain("rule 01")
    expect(top).not.toContain("rule 30")
    expect(top).toContain("ok")

    for (let index = 0; index < 20; index++) app.mockInput.pressArrow("down")
    await app.renderOnce()
    await app.renderOnce()
    const bottom = app.captureCharFrame()
    expect(bottom).toContain("rule 30")
    expect(bottom).toContain("ok")
  } finally {
    app.renderer.destroy()
  }
})
