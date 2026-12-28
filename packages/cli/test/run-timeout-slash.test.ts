import { describe, expect, test } from "bun:test"
import path from "node:path"
import { renderHelp } from "./fixture/help"
import { tmpdir } from "./fixture/tmpdir"
import { EXIT } from "../src/run/outcome"
import { parseSlashCommand, slashCommand } from "../src/run/run"
import { stopExitCode, stopNote } from "../src/run/noninteractive"

async function cli(args: string[]) {
  await using home = await tmpdir()
  const child = Bun.spawn([process.execPath, "run", "src/index.ts", ...args], {
    cwd: path.join(import.meta.dir, ".."),
    stdout: "pipe",
    stderr: "pipe",
    // A temporary home: nothing here may reach a real settings folder or a background server.
    env: {
      ...process.env,
      HOME: home.path,
      XDG_CONFIG_HOME: path.join(home.path, "config"),
      XDG_DATA_HOME: path.join(home.path, "data"),
      XDG_STATE_HOME: path.join(home.path, "state"),
      XDG_CACHE_HOME: path.join(home.path, "cache"),
    },
  })
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { stdout, stderr, exitCode }
}

describe("run --timeout", () => {
  test("uses exit code 7, which no other stop reason takes", () => {
    expect(EXIT.timeout).toBe(7)
    expect(stopExitCode("timeout")).toBe(7)
    expect(stopExitCode("turns")).toBe(5)
    expect(stopExitCode("cost")).toBe(6)
  })

  test("says which limit stopped the run and its value", () => {
    expect(stopNote("timeout", { timeoutMs: 30_000 })).toBe("Stopped at --timeout 30 seconds.")
    expect(stopNote("turns", { maxTurns: 3 })).toBe("Stopped at --max-turns 3.")
    expect(stopNote("cost", { maxCost: 2 })).toBe("Stopped at --max-cost 2 dollars.")
  })

  test("is listed in the run help with its default", async () => {
    const result = await renderHelp(["run", "--help"])
    expect(result.stdout).toMatch(/--timeout integer\s+Stop the run after this many seconds, cleanly \(exit code 7\); 0 means no limit/)
  })

  test("rejects a negative value before anything starts", async () => {
    const result = await cli(["run", "--timeout", "-1", "hello"])
    expect(result.exitCode).not.toBe(0)
    expect(result.stdout + result.stderr).toMatch(/timeout/i)
  }, 30_000)
})

describe("run slash commands", () => {
  test("reads a command name and its arguments", () => {
    expect(parseSlashCommand("/usage")).toEqual({ name: "usage", args: "" })
    expect(parseSlashCommand("/review the diff  now")).toEqual({ name: "review", args: "the diff  now" })
    expect(parseSlashCommand("  /compact  ")).toEqual({ name: "compact", args: "" })
  })

  test("leaves text that is not a command as the prompt", () => {
    expect(parseSlashCommand("explain this")).toBeUndefined()
    expect(parseSlashCommand("/home/user/project fix it")).toBeUndefined()
    expect(parseSlashCommand("/ alone")).toBeUndefined()
    expect(parseSlashCommand("%build run the tests")).toBeUndefined()
  })
})

describe("run stream-json format", () => {
  test("is accepted by the run help next to json", async () => {
    const result = await renderHelp(["run", "--help"])
    expect(result.stdout).toMatch(/stream-json/)
  })
})

describe("run slash commands in another folder", () => {
  test("asks for the commands of the folder the run works in", async () => {
    const asked: unknown[] = []
    const client = {
      command: {
        list: async (input?: { location?: unknown }) => {
          asked.push(input?.location)
          return { data: [{ name: "review" }] }
        },
      },
    }
    const found = await slashCommand(client as never, { directory: "/work/project" } as never, "/review now")
    expect(found).toEqual({ name: "review", args: "now" })
    expect(asked).toEqual([{ directory: "/work/project" }])
  })
})
