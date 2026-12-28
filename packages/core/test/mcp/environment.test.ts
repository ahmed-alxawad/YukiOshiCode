import { describe, expect, test } from "bun:test"
import { McpEnvironment } from "../../src/mcp/environment"

const host = {
  PATH: "/usr/bin",
  HOME: "/home/user",
  LC_TIME: "de_DE",
  HTTPS_PROXY: "http://proxy.test:8080",
  OPENAI_API_KEY: "sk-host-secret",
  AWS_SECRET_ACCESS_KEY: "aws-host-secret",
  GITHUB_TOKEN: "ghp_host_secret",
  UNSET: undefined,
} as NodeJS.ProcessEnv

describe("local MCP base environment", () => {
  test("keeps the base variables and proxy settings, never credentials", () => {
    const base = McpEnvironment.hostBase(host, "linux")
    expect(base).toEqual({
      PATH: "/usr/bin",
      HOME: "/home/user",
      LC_TIME: "de_DE",
      HTTPS_PROXY: "http://proxy.test:8080",
    })
  })

  test("matches Windows names case-insensitively", () => {
    const base = McpEnvironment.hostBase({ path: "C:\\bin", SystemRoot: "C:\\Windows", API_KEY: "x" } as NodeJS.ProcessEnv, "win32")
    expect(base).toEqual({ path: "C:\\bin", SystemRoot: "C:\\Windows" })
  })
})

describe("spawn environment", () => {
  test("a local server gets the base variables plus its own, and the spawner does not add the rest", () => {
    const spawn = McpEnvironment.spawnEnvironment(true, { TOKEN: "server-token" }, false, host, "linux")
    expect(spawn).toEqual({
      env: { PATH: "/usr/bin", HOME: "/home/user", LC_TIME: "de_DE", HTTPS_PROXY: "http://proxy.test:8080", TOKEN: "server-token" },
      extendEnv: false,
    })
  })

  test("a workspace server gets only its configured variables, and the workspace supplies the rest", () => {
    const spawn = McpEnvironment.spawnEnvironment(false, { TOKEN: "server-token" }, false, host, "linux")
    expect(spawn).toEqual({ env: { TOKEN: "server-token" }, extendEnv: true })
  })

  test("a server that opts in gets every host variable, its own still applied last", () => {
    const spawn = McpEnvironment.spawnEnvironment(true, { PATH: "/opt/bin" }, true, host, "linux")
    expect(spawn.env.OPENAI_API_KEY).toBe("sk-host-secret")
    expect(spawn.env.PATH).toBe("/opt/bin")
  })

  test("a configured variable overrides the base value", () => {
    const spawn = McpEnvironment.spawnEnvironment(true, { PATH: "/opt/bin" }, false, host, "linux")
    expect(spawn.env.PATH).toBe("/opt/bin")
  })
})
