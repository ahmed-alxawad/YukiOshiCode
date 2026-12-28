import { afterAll, beforeAll, expect, test } from "bun:test"
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { checkImageName, imageSource, pullImage, runProgram, type PullOptions } from "./vm-image"

// Only a fake engine: a script that appends its arguments to a log. No docker or podman is run here.
let dir = ""
let fake = ""
let fakeJs = ""
let log = ""

beforeAll(() => {
  dir = mkdtempSync(path.join(tmpdir(), "vm-image-test-"))
  fake = path.join(dir, "fake-engine")
  log = path.join(dir, "calls.log")
  writeFileSync(fake, `#!/bin/sh\necho "$@" >> '${log}'\nexit 0\n`)
  chmodSync(fake, 0o755)
  // Windows cannot start a shebang script, and the runner never uses a shell: so the fake is a JavaScript file
  // that the test's own runtime starts, with the same log.
  fakeJs = path.join(dir, "fake-engine.js")
  writeFileSync(fakeJs, `require("node:fs").appendFileSync(${JSON.stringify(log)}, process.argv.slice(2).join(" ") + "\\n")\n`)
})

afterAll(() => rmSync(dir, { recursive: true, force: true }))

interface Probe {
  asked: number
  lines: string[]
}

/** Options that run the fake engine; the question checks that nothing has run yet. */
function setup(overrides: Partial<PullOptions>, answer = "") {
  const probe: Probe = { asked: 0, lines: [] }
  const options: PullOptions = {
    engine: "podman",
    image: "redis:7",
    yes: false,
    terminal: true,
    ask: async () => {
      probe.asked += 1
      expect(existsSync(log)).toBe(false)
      return answer
    },
    run: (_program, args) =>
      process.platform === "win32" ? runProgram(process.execPath, [fakeJs, ...args]) : runProgram(fake, args),
    write: (line) => probe.lines.push(line),
    ...overrides,
  }
  return { options, probe }
}

test("the plan is shown before the question, with the source and an unknown size", async () => {
  const { options, probe } = setup({}, "n")
  await pullImage(options)
  const text = probe.lines.join("\n")
  expect(probe.lines[0]).toBe("image:   redis:7")
  expect(text).toContain("source:  no registry named")
  expect(text).toContain("size:    unknown")
  expect(text).toContain("command: podman pull redis:7")
})

test("the default answer is no: nothing runs", async () => {
  const { options, probe } = setup({}, "")
  expect(await pullImage(options)).toEqual({ status: "declined" })
  expect(probe.asked).toBe(1)
  expect(existsSync(log)).toBe(false)
})

test("answers other than yes decline and run nothing", async () => {
  for (const answer of ["n", "no", "yes please", "sure"]) {
    const { options } = setup({}, answer)
    expect(await pullImage(options)).toEqual({ status: "declined" })
  }
  expect(existsSync(log)).toBe(false)
})

test("yes at a terminal pulls through the engine as one argument list", async () => {
  const { options } = setup({}, "y")
  expect(await pullImage(options)).toEqual({ status: "pulled" })
  expect(readFileSync(log, "utf8")).toBe("pull redis:7\n")
  rmSync(log, { force: true })
})

test("--yes skips the question but a terminal is still required", async () => {
  const asked = setup({ yes: true })
  expect(await pullImage(asked.options)).toEqual({ status: "pulled" })
  expect(asked.probe.asked).toBe(0)
  rmSync(log, { force: true })

  const noTerminal = setup({ yes: true, terminal: false })
  expect(await pullImage(noTerminal.options)).toEqual({ status: "no-terminal" })
  expect(noTerminal.probe.asked).toBe(0)
  expect(existsSync(log)).toBe(false)
})

test("without a terminal nothing is asked and nothing runs, even when the answer would be yes", async () => {
  const { options, probe } = setup({ terminal: false }, "y")
  expect(await pullImage(options)).toEqual({ status: "no-terminal" })
  expect(probe.asked).toBe(0)
  expect(existsSync(log)).toBe(false)
})

test("a failed pull reports the exit code", async () => {
  const { options } = setup({ yes: true, run: async () => 3 })
  expect(await pullImage(options)).toEqual({ status: "failed", code: 3 })
})

test("an image name that could be an option or a shell word is refused before anything is shown", async () => {
  for (const image of ["-x", "redis 7", "a;rm -rf /", ""]) {
    const { options, probe } = setup({ image, yes: true })
    await expect(pullImage(options)).rejects.toThrow()
    expect(probe.lines).toEqual([])
  }
  expect(existsSync(log)).toBe(false)
})

test("the source is read from the name only", () => {
  expect(imageSource("redis:7")).toEqual({ registry: "docker.io", named: false })
  expect(imageSource("ghcr.io/owner/agents:1")).toEqual({ registry: "ghcr.io", named: true })
  expect(imageSource("localhost:5000/agents:1")).toEqual({ registry: "localhost:5000", named: true })
  expect(() => checkImageName("yukioshi-agents@sha256:abc")).not.toThrow()
})
