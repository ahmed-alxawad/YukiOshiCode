import { expect, test } from "bun:test"
import { testRender } from "@opentui/solid"
import { ConfigProvider } from "../../src/config"
import { ThemeProvider } from "../../src/context/theme"
import { FileChangesSummary } from "../../src/component/file-changes-summary"
import { TestTuiContexts } from "../fixture/tui-environment"
import { createTuiResolvedConfig } from "../fixture/tui-runtime"

test("renders the sorted per-turn file summary and hides empty changes", async () => {
  const setup = await testRender(
    () => (
      <TestTuiContexts>
        <ConfigProvider config={createTuiResolvedConfig()}>
          <ThemeProvider mode="dark" source={{ discover: async () => ({}) }}>
            <FileChangesSummary
              diffs={[
                { file: "src/z.ts", additions: 0, deletions: 4, status: "deleted" },
                { file: "src/a.ts", additions: 6, deletions: 1, status: "added" },
              ]}
            />
            <FileChangesSummary diffs={[]} />
          </ThemeProvider>
        </ConfigProvider>
      </TestTuiContexts>
    ),
    { width: 80, height: 8 },
  )

  try {
    await setup.renderOnce()
    const frame = setup.captureCharFrame()
    expect(frame).toContain("Changed 2 files")
    expect(frame.indexOf("src/a.ts")).toBeLessThan(frame.indexOf("src/z.ts"))
    expect(frame).toContain("(new)")
    expect(frame).toContain("(deleted)")
    expect(frame).toContain("+6")
    expect(frame).toContain("−4")
    expect(frame).not.toContain("Changed 0 files")
  } finally {
    setup.renderer.destroy()
  }
})
