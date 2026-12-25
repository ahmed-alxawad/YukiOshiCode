import { expect, test } from "bun:test"
import { runInTerminal } from "../src/terminal-program"

function fakeRenderer() {
  const calls: string[] = []
  return {
    calls,
    renderer: {
      suspend: () => calls.push("suspend"),
      resume: () => calls.push("resume"),
      requestRender: () => calls.push("render"),
      currentRenderBuffer: { clear: () => calls.push("clear") },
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
  expect(calls).toEqual(["suspend", "clear", "clear", "resume", "render"])
})

test("restores the screen when the program cannot start", async () => {
  const { renderer, calls } = fakeRenderer()
  await expect(
    runInTerminal({
      renderer: renderer as never,
      command: "yukioshi-program-that-does-not-exist",
      args: [],
      cwd: process.cwd(),
    }),
  ).rejects.toThrow()
  expect(calls.at(-2)).toBe("resume")
  expect(calls.at(-1)).toBe("render")
})
