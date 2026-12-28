import { describe, expect, test } from "bun:test"
import { backendArguments } from "../src/start"

// The options a new backend is started with. A backend that is already running keeps its own.

describe("backendArguments", () => {
  test("passes the Windows sandbox on for Windows, unless the agent sandbox is off", () => {
    expect(backendArguments({ dataDir: "/data" }, "win32")).toEqual(["--data-dir", "/data", "--windows-sandbox", "on"])
    expect(backendArguments({ dataDir: "/data", sandbox: true }, "win32")).toEqual([
      "--data-dir", "/data", "--agent-sandbox", "on", "--windows-sandbox", "on",
    ])
    expect(backendArguments({ dataDir: "/data", sandbox: false }, "win32")).toEqual([
      "--data-dir", "/data", "--agent-sandbox", "off",
    ])
  })

  test("never passes the Windows sandbox on other systems", () => {
    expect(backendArguments({ dataDir: "/data" }, "linux")).toEqual(["--data-dir", "/data"])
    expect(backendArguments({ dataDir: "/data" }, "darwin")).toEqual(["--data-dir", "/data"])
  })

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

  test("maxRunning adds --max-running with the number of jobs that run at once", () => {
    expect(backendArguments({ dataDir: "/data", maxRunning: 4 })).toEqual(["--data-dir", "/data", "--max-running", "4"])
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

describe("the sandbox and the kept variables reach a backend started now", () => {
  test("sandbox off and each kept variable are passed on", () => {
    expect(backendArguments({ dataDir: "/data", sandbox: false, envKeep: { claude: ["AWS_PROFILE"] } })).toEqual([
      "--data-dir",
      "/data",
      "--agent-sandbox",
      "off",
      "--env-keep",
      "claude=AWS_PROFILE",
    ])
  })
})

describe("the container protection reaches a backend started now", () => {
  test("an engine with its image is passed as --agent-vm and --vm-image", () => {
    expect(backendArguments({ dataDir: "/data", vm: { engine: "docker", image: "yukioshi-agents:1" } })).toEqual([
      "--data-dir",
      "/data",
      "--agent-vm",
      "docker",
      "--vm-image",
      "yukioshi-agents:1",
    ])
  })

  test("engine off passes no container flag: off is the backend's default", () => {
    expect(backendArguments({ dataDir: "/data", vm: { engine: "off" } })).toEqual(["--data-dir", "/data"])
  })

  test("an engine without an image, or an image without an engine, never starts the backend", () => {
    expect(() => backendArguments({ dataDir: "/data", vm: { engine: "podman" } })).toThrow("no image is set")
    expect(() => backendArguments({ dataDir: "/data", vm: { engine: "off", image: "x" } })).toThrow("engine is off")
  })

  test("no vm option passes no container flags", () => {
    expect(backendArguments({ dataDir: "/data" })).not.toContain("--agent-vm")
  })
})

test("requireAgentSandbox adds --require-agent-sandbox, and only when true", () => {
  expect(backendArguments({ dataDir: "/data", requireAgentSandbox: true })).toEqual([
    "--data-dir",
    "/data",
    "--require-agent-sandbox",
  ])
  expect(backendArguments({ dataDir: "/data", requireAgentSandbox: false })).toEqual(["--data-dir", "/data"])
})
