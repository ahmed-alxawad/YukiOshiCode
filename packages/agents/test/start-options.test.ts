import { describe, expect, test } from "bun:test"
import { backendArguments } from "../src/start"

// The options a new backend is started with. A backend that is already running keeps its own.

describe("backendArguments", () => {
  test("only the data folder when no option is set", () => {
    expect(backendArguments({ dataDir: "/data" })).toEqual(["--data-dir", "/data"])
  })

  test("keepRunning adds --keep-running", () => {
    expect(backendArguments({ dataDir: "/data", keepRunning: true })).toEqual([
      "--data-dir",
      "/data",
      "--keep-running",
    ])
  })

  test("each program is given as agent=program, in the order it was set", () => {
    const programs = { codex: "codex", claude: "/opt/bin/claude" }
    expect(backendArguments({ dataDir: "/data", programs })).toEqual([
      "--data-dir",
      "/data",
      "--program",
      "codex=codex",
      "--program",
      "claude=/opt/bin/claude",
    ])
  })

  test("an unset program is left out, so the backend looks the agent up in PATH", () => {
    expect(backendArguments({ dataDir: "/data", programs: { claude: undefined } })).toEqual(["--data-dir", "/data"])
  })
})
