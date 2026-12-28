import { expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { pluginSummary } from "../src/plugin/claude-review"
import { formatSkillCosts } from "../src/skill/doctor"
import { tailLines } from "../src/support/diagnostics"

// Text that would clear the screen and write the clipboard if it reached the terminal as it is.
const BAD = "a\u001b[2J\u001b]52;c;eA==\u0007\nfake line"
const clean = (lines: string[]) => {
  expect(lines.join("")).not.toMatch(/[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/)
  expect(lines.join("")).toContain("\\x1b")
}

test("the plugin review prints a source's text without control characters", () => {
  clean(
    pluginSummary({
      name: "p",
      url: "u",
      commands: [BAD],
      skippedCommands: [],
      agents: [],
      skills: [],
      droppedFields: {},
      skippedHooks: [{ event: "SessionStart", command: BAD }],
      skippedMcp: [],
      installedAt: "",
    }),
  )
})

test("skill doctor prints a skill's name without control characters", () => {
  clean(formatSkillCosts([{ name: BAD, description: "d", tokens: 1, file: "f", warnings: [] }]))
})

test("log lines are shown without control characters", async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "terminal-text-"))
  try {
    await fs.writeFile(path.join(dir, "log"), "from a server: \u001b[2J\n")
    clean(await tailLines(path.join(dir, "log"), 5))
  } finally {
    await fs.rm(dir, { recursive: true, force: true })
  }
})
