import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { runDelegate } from "@yukioshi/core/delegate/client"

// A mock ACP agent that answers in the mode given as its first argument, so no real coding agent runs.
const mockScript = path.resolve(import.meta.dir, "mock-acp-agent.ts")
const bunBin = process.execPath

const cwdFor = async (name: string) => fs.mkdtemp(path.join(os.tmpdir(), `delegate-${name}-`))

const runWith = (cwd: string, agentName: string, command: string[], overrides: Partial<Parameters<typeof runDelegate>[0]> = {}) =>
  runDelegate({
    agentName,
    agentConfig: { command },
    prompt: "hello",
    cwd,
    abortSignal: new AbortController().signal,
    clientVersion: "test",
    askPermission: async () => ({ outcome: "cancelled" }),
    ...overrides,
  })

describe("delegate ACP client with a mock agent", () => {
  test("a prompt streams the agent's reply and reports the files it names", async () => {
    const cwd = await cwdFor("roundtrip")
    try {
      const progress: string[] = []
      const result = await runWith(cwd, "mock", [bunBin, mockScript, "normal"], {
        onProgress: (title) => progress.push(title),
      })

      expect(result.finalMessage).toContain("Listing files in directory:")
      expect(result.finalMessage).toContain("- file1.txt")
      expect(result.filesChanged).toEqual(expect.arrayContaining(["file1.txt", "file2.ts"]))
      expect(result.stopReason).toBe("end_turn")
      expect(progress.some((title) => title.includes("working"))).toBe(true)
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("a file the agent writes over ACP lands in the project and is reported", async () => {
    const cwd = await cwdFor("write")
    try {
      const result = await runWith(cwd, "mock", [bunBin, mockScript, "write-file"])

      expect(result.filesChanged).toContain("created-by-agent.txt")
      expect(await fs.readFile(path.join(cwd, "created-by-agent.txt"), "utf8")).toBe("File content written over ACP")
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("an allowed permission request picks the allow option", async () => {
    const cwd = await cwdFor("allow")
    try {
      const result = await runWith(cwd, "mock", [bunBin, mockScript, "with-permission"], {
        askPermission: async (_call, options) => {
          const allow = options.find((option) => option.kind === "allow_once")!
          return { outcome: "selected", optionId: allow.optionId }
        },
      })

      expect(result.finalMessage).toContain('Permission outcome: {"outcome":"selected","optionId":"allow_1"}')
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("a refused permission request picks the reject option", async () => {
    const cwd = await cwdFor("deny")
    try {
      const result = await runWith(cwd, "mock", [bunBin, mockScript, "with-permission"], {
        askPermission: async (_call, options) => {
          const deny = options.find((option) => option.kind === "reject_once")!
          return { outcome: "selected", optionId: deny.optionId }
        },
      })

      expect(result.finalMessage).toContain('Permission outcome: {"outcome":"selected","optionId":"deny_1"}')
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("a command that does not exist fails with a message that names it", async () => {
    const cwd = await cwdFor("missing")
    try {
      const error = await runWith(cwd, "nonexistent-agent", ["non-existent-binary-cmd-xyz-987"]).then(
        () => undefined,
        (err: Error) => err,
      )

      expect(error?.message).toContain('Agent "nonexistent-agent" failed to start')
      expect(error?.message).toContain("non-existent-binary-cmd-xyz-987")
      expect(error?.message).toContain("is installed and available in PATH")
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("an agent that reports a login problem says how to log in", async () => {
    const cwd = await cwdFor("auth")
    try {
      const error = await runWith(cwd, "mock-auth", [bunBin, mockScript, "auth-error"]).then(
        () => undefined,
        (err: Error) => err,
      )

      expect(error?.message).toContain('Agent "mock-auth" is not logged in')
      expect(error?.message).toContain('Please log in first using "mock-auth login"')
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })

  test("an agent that never answers is stopped at the handshake timeout", async () => {
    const cwd = await cwdFor("timeout")
    try {
      const started = Date.now()
      const error = await runWith(cwd, "mock-timeout", [bunBin, mockScript, "hang"], {
        handshakeTimeoutMs: 400,
      }).then(
        () => undefined,
        (err: Error) => err,
      )

      expect(error).toBeDefined()
      expect(Date.now() - started).toBeLessThan(20_000)
    } finally {
      await fs.rm(cwd, { recursive: true, force: true })
    }
  })
})
