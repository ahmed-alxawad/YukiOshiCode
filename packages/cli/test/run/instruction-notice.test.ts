import { describe, expect, test } from "bun:test"
import fs from "fs"
import os from "os"
import path from "path"
import { ProjectTrust } from "@yukioshi/core/project/trust"
import { instructionNotice, printInstructionNotice } from "../../src/run/instruction-notice"

describe("run instruction notice", () => {
  const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "yk-notice-")))
  const state = path.join(base, "state")
  const project = path.join(base, "project")
  const plain = path.join(base, "plain")
  fs.mkdirSync(state)
  fs.mkdirSync(project)
  fs.mkdirSync(plain)
  fs.writeFileSync(path.join(project, "AGENTS.md"), "project rules")

  test("an untrusted project with instruction files gets one stderr line", async () => {
    const lines: string[] = []
    await printInstructionNotice(project, state, (text) => lines.push(text))
    expect(lines.length).toBe(1)
    expect(lines[0]).toContain("yukioshi trust")
    expect(lines[0].trim().split("\n").length).toBe(1)
  })

  test("a trusted project shows nothing", async () => {
    await ProjectTrust.grant(await ProjectTrust.resolveRoot(project), state)
    expect(await instructionNotice(project, state)).toBeUndefined()
  })

  test("an untrusted project without instruction files shows nothing", async () => {
    expect(await instructionNotice(plain, state)).toBeUndefined()
  })
})
