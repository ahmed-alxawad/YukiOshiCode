import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { copyFile, readFile, stat, utimes, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { installEmbedded, resolveProgram, sha256Hex } from "../src/program"
import { makeDataDir, removeDataDir } from "./helpers"

let dataDir: string
let sourceFile: string
const bytes = new TextEncoder().encode("#!/bin/sh\necho backend\n")
const digest = sha256Hex(bytes)

beforeEach(async () => {
  dataDir = await makeDataDir()
  sourceFile = join(dataDir, "embedded-source")
  await writeFile(sourceFile, bytes)
})

afterEach(async () => {
  await removeDataDir(dataDir)
})

const embedded = () => ({ file: sourceFile, sha256: digest, version: "0.0.0" })

describe("installEmbedded", () => {
  test("copies the program under a name with its hash", async () => {
    const target = await installEmbedded(dataDir, embedded())
    expect(target).toBe(join(dataDir, "agents", "bin", `yukioshi-agentd-${digest.slice(0, 16)}`))
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
  })

  test("replaces a damaged copy before it is used", async () => {
    const target = await installEmbedded(dataDir, embedded())
    await writeFile(target, "damaged")
    await installEmbedded(dataDir, embedded())
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
  })

  test("lets two installs at the same time finish with the same program", async () => {
    const [first, second] = await Promise.all([
      installEmbedded(dataDir, embedded()),
      installEmbedded(dataDir, embedded()),
    ])
    expect(first).toBe(second)
    expect(await readFile(first)).toEqual(Buffer.from(bytes))
  })

  test("refuses a program that does not match its checksum", async () => {
    const error = await installEmbedded(dataDir, { ...embedded(), sha256: "0".repeat(64) }).catch((caught) => caught)
    expect(error.code).toBe("program")
    expect(error.message).toContain("checksum")
  })
})

describe("installEmbedded cleans up old copies", () => {
  const binDir = () => join(dataDir, "agents", "bin")
  const oldName = "yukioshi-agentd-1111111111111111"

  async function ageFile(path: string) {
    const twoHoursAgo = new Date(Date.now() - 2 * 60 * 60 * 1000)
    await utimes(path, twoHoursAgo, twoHoursAgo)
  }

  async function exists(path: string) {
    return stat(path).then(
      () => true,
      () => false,
    )
  }

  test("deletes an old copy that no process runs", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const old = join(binDir(), oldName)
    await writeFile(old, "old release")
    await ageFile(old)
    await installEmbedded(dataDir, embedded())
    expect(await exists(old)).toBe(false)
    expect(await exists(target)).toBe(true)
  })

  test("keeps a recent copy, which may be starting now", async () => {
    await installEmbedded(dataDir, embedded())
    const recent = join(binDir(), oldName)
    await writeFile(recent, "old release")
    await installEmbedded(dataDir, embedded())
    expect(await exists(recent)).toBe(true)
  })

  test("keeps temporary files that an install is still writing", async () => {
    await installEmbedded(dataDir, embedded())
    const temporary = join(binDir(), `${oldName}.123.uuid.tmp`)
    await writeFile(temporary, "half written")
    await ageFile(temporary)
    await installEmbedded(dataDir, embedded())
    expect(await exists(temporary)).toBe(true)
  })

  test.skipIf(process.platform === "win32")("keeps an old copy that a process runs", async () => {
    await installEmbedded(dataDir, embedded())
    const running = join(binDir(), oldName)
    await copyFile("/bin/sleep", running)
    await ageFile(running)
    const child = Bun.spawn([running, "30"], { stdout: "ignore", stderr: "ignore" })
    try {
      await installEmbedded(dataDir, embedded())
      expect(await exists(running)).toBe(true)
    } finally {
      child.kill()
      await child.exited
    }
  })
})

describe("resolveProgram", () => {
  test("uses the path given", async () => {
    expect(await resolveProgram({ dataDir, program: sourceFile })).toBe(sourceFile)
  })

  test("fails when the build has no program and no path was given", async () => {
    const error = await resolveProgram({ dataDir, embedded: null }).catch((caught) => caught)
    expect(error.code).toBe("program")
  })
})
