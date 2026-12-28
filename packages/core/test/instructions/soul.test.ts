import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { Instructions } from "../../src/instructions/index"
import { readSoul } from "../../src/instructions/builtins"

describe("SOUL.md in the config folder", () => {
  test("is off when the file does not exist", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "soul-"))
    expect(await readSoul(path.join(dir, "SOUL.md"))).toBe(Instructions.removed)
    await fs.rm(dir, { recursive: true, force: true })
  })

  test("is off when the file has only whitespace", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "soul-"))
    await fs.writeFile(path.join(dir, "SOUL.md"), "  \n\n")
    expect(await readSoul(path.join(dir, "SOUL.md"))).toBe(Instructions.removed)
    await fs.rm(dir, { recursive: true, force: true })
  })

  test("is read when the file exists, and cut at the size limit", async () => {
    const dir = await fs.mkdtemp(path.join(os.tmpdir(), "soul-"))
    await fs.writeFile(path.join(dir, "SOUL.md"), `  Calm and precise.  ${"x".repeat(9_000)}`)
    const soul = await readSoul(path.join(dir, "SOUL.md"))
    expect(typeof soul).toBe("string")
    expect((soul as string).startsWith("Calm and precise.")).toBe(true)
    expect((soul as string).length).toBe(8_000)
    await fs.rm(dir, { recursive: true, force: true })
  })
})
