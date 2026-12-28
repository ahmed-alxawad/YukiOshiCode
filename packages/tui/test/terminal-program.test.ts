import { afterAll, beforeAll, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { programFound, runInTerminal } from "../src/terminal-program"

let dir = ""
beforeAll(() => {
  dir = mkdtempSync(path.join(tmpdir(), "terminal-program-test-"))
  mkdirSync(path.join(dir, "bin"))
  writeFileSync(path.join(dir, "bin", "agent.CMD"), "@echo off\n")
})
afterAll(() => rmSync(dir, { recursive: true, force: true }))

// Like the terminal renderer: its buffer is only drawn into inside a frame, so clear() outside one throws,
// and the renderer is suspended from suspend() until resume() is done.
function fakeRenderer() {
  const calls: string[] = []
  return {
    calls,
    renderer: {
      suspend: async () => {
        calls.push("suspend")
      },
      resume: async () => {
        calls.push("resume")
      },
      requestRender: () => calls.push("render"),
      currentRenderBuffer: {
        clear: () => {
          throw new Error("Session scene drawing requires an active next frame")
        },
      },
    },
  }
}

test("gives the terminal to the program and takes it back with its exit code", async () => {
  const { renderer, calls } = fakeRenderer()
  const exit = await runInTerminal({
    renderer: renderer as never,
    command: process.execPath,
    args: ["-e", "process.exit(3)"],
    cwd: process.cwd(),
  })
  expect(exit).toEqual({ code: 3, signal: null })
  expect(calls).toEqual(["suspend", "resume", "render"])
})

test("restores the screen when the program cannot start", async () => {
  const { renderer, calls } = fakeRenderer()
  await expect(
    runInTerminal({
      renderer: renderer as never,
      command: "/nonexistent/yukioshi-agent-program",
      args: [],
      cwd: process.cwd(),
    }),
  ).rejects.toThrow()
  expect(calls).toEqual(["suspend", "resume", "render"])
})

test("takes the terminal back when the program crashes, and says how it ended", async () => {
  // Windows has no SIGKILL exit: a program that ends with a code is the crash there. Its arguments go through
  // cmd, so they carry no quotes or spaces.
  const windows = process.platform === "win32"
  const { renderer, calls } = fakeRenderer()
  const exit = await runInTerminal({
    renderer: renderer as never,
    command: process.execPath,
    args: ["-e", windows ? "process.exit(7)" : "process.kill(process.pid, 'SIGKILL')"],
    cwd: process.cwd(),
  })
  expect(exit).toEqual(windows ? { code: 7, signal: null } : { code: null, signal: "SIGKILL" })
  expect(calls).toEqual(["suspend", "resume", "render"])
})

test("on Windows a program is looked up on PATH with its extensions, and a missing one is not found", () => {
  const env = { PATH: path.join(dir, "bin"), PATHEXT: ".COM;.EXE;.CMD" }
  expect(programFound("agent", { platform: "win32", env })).toBe(true)
  expect(programFound("agent.CMD", { platform: "win32", env })).toBe(true)
  expect(programFound("missing", { platform: "win32", env })).toBe(false)
  expect(programFound(path.join(dir, "bin", "agent"), { platform: "win32", env })).toBe(true)
  expect(programFound(path.join(dir, "nowhere", "agent"), { platform: "win32", env })).toBe(false)
  expect(programFound("/nonexistent/yukioshi-agent-program", { platform: "linux", env })).toBe(true)
})
