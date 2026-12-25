import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { chmod, copyFile, readFile, rename, stat, symlink, utimes, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { installEmbedded, linkedPrograms, removeOldCopies, resolveProgram, sha256Hex } from "../src/program"
import { logPath } from "../src/socket"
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

  test.skipIf(process.getuid?.() === 0)("keeps a copy that cannot be deleted, logs it and still starts", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const old = join(binDir(), oldName)
    await writeFile(old, "old release")
    await ageFile(old)
    await chmod(binDir(), 0o555)
    try {
      expect(await installEmbedded(dataDir, embedded())).toBe(target)
      expect(await exists(old)).toBe(true)
      expect(await readFile(logPath(dataDir), "utf8")).toContain(oldName)
    } finally {
      await chmod(binDir(), 0o700)
    }
  })

  test.skipIf(process.platform === "win32")("recognises a running copy when the bin folder is a link", async () => {
    await installEmbedded(dataDir, embedded())
    const realBin = join(dataDir, "real-bin")
    await rename(binDir(), realBin)
    await symlink(realBin, binDir())
    const running = join(realBin, oldName)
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

describe("removeOldCopies", () => {
  test("keeps every old copy and logs why when the running programs cannot be listed", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const binDir = join(dataDir, "agents", "bin")
    const old = join(binDir, "yukioshi-agentd-1111111111111111")
    await writeFile(old, "old release")
    const twoHoursAgo = new Date(Date.now() - 2 * 60 * 60 * 1000)
    await utimes(old, twoHoursAgo, twoHoursAgo)
    await removeOldCopies(dataDir, binDir, target, async () => {
      throw new Error("ps is not installed")
    })
    expect(await stat(old).then(() => true, () => false)).toBe(true)
    expect(await readFile(logPath(dataDir), "utf8")).toContain("ps is not installed")
  })

  test("deletes an unused copy and keeps the running one when some processes cannot be read", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const binDir = join(dataDir, "agents", "bin")
    const unused = join(binDir, "yukioshi-agentd-1111111111111111")
    const running = join(binDir, "yukioshi-agentd-2222222222222222")
    const twoHoursAgo = new Date(Date.now() - 2 * 60 * 60 * 1000)
    for (const path of [unused, running]) {
      await writeFile(path, "old release")
      await utimes(path, twoHoursAgo, twoHoursAgo)
    }
    const fail = (code: string) => Object.assign(new Error(code), { code })
    const exeOf = (pid: string) => {
      if (pid === "1") return Promise.reject(fail("EACCES"))
      if (pid === "2") return Promise.resolve(running)
      return Promise.reject(fail("ESRCH"))
    }
    await removeOldCopies(dataDir, binDir, target, () => linkedPrograms(["1", "2", "3"], exeOf))
    expect(await stat(unused).then(() => true, () => false)).toBe(false)
    expect(await stat(running).then(() => true, () => false)).toBe(true)
    expect(await stat(logPath(dataDir)).then(() => true, () => false)).toBe(false)
  })

  test("does not stop the start when the bin folder cannot be read", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const missing = join(dataDir, "agents", "no-such-bin")
    await removeOldCopies(dataDir, missing, target)
    expect(await readFile(logPath(dataDir), "utf8")).toContain("could not be checked")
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
