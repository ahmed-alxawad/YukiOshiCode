import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { closeSync, mkdirSync, mkdtempSync, openSync, realpathSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { backendSupport } from "../src/backend"
import { generate } from "../src/bubblewrap"
import { shellProfile } from "../src/policy"

// A sandboxed command must not inherit the program's open files or sockets: only the standard streams.
const available = process.platform === "linux" && backendSupport({ mode: "deny", allowedHosts: [] }).available

let base = ""
let work = ""

beforeAll(() => {
  base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-descriptors-")))
  work = path.join(base, "work")
  mkdirSync(work)
})

afterAll(() => rmSync(base, { recursive: true, force: true }))

describe.skipIf(!available)("descriptors of a sandboxed command", () => {
  test("the sandboxed shell has only its standard streams, not the program's open files", () => {
    const profile = shellProfile({
      project: [work],
      writable: [],
      protected: [],
      temporary: path.join(base, "tmp"),
      home: path.join(base, "home"),
      network: "allow",
      platform: "linux",
    })
    const held = openSync(path.join(base, "held"), "w")
    const launch = generate(profile, { command: "/bin/sh", args: ["-c", "ls /proc/$$/fd"], cwd: work }, "/usr/bin/bwrap")
    const result = spawnSync(launch.command, [...launch.args], { encoding: "utf8", timeout: 20_000 })
    closeSync(held)
    const fds = result.stdout.trim().split("\n").map(Number)
    expect(fds.every((fd) => fd <= 3)).toBe(true)
    expect(fds).not.toContain(held)
  })
})
