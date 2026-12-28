import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { chmod, copyFile, readdir, readFile, rename, stat, symlink, utimes, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { installEmbedded, installLauncher, LAUNCHER_NAME, linkedPrograms, recordServiceProgram, removeOldCopies, resolveProgram, sha256Hex } from "../src/program"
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

/** Runs a copy of the shell until it is killed. Right after a spawn the process may not be the copy yet, so this waits for its first output. */
async function startCopy(program: string) {
  const child = Bun.spawn([program, "-c", "echo started; read line"], { stdin: "pipe", stdout: "pipe", stderr: "ignore" })
  await child.stdout.getReader().read()
  return child
}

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

describe("installEmbedded with the Windows launcher", () => {
  const launcherBytes = new TextEncoder().encode("launcher")
  let launcherFile: string

  beforeEach(async () => {
    launcherFile = join(dataDir, "embedded-launcher")
    await writeFile(launcherFile, launcherBytes)
  })

  const withLauncher = () => ({ ...embedded(), sandboxLauncher: { file: launcherFile, sha256: sha256Hex(launcherBytes) } })

  test("unpacks the launcher beside the backend under its exact name", async () => {
    const target = await installEmbedded(dataDir, withLauncher())
    expect(await readFile(join(target, "..", "yukioshi-sandbox-windows.exe"))).toEqual(Buffer.from(launcherBytes))
  })

  test("replaces a damaged launcher before a start", async () => {
    await installEmbedded(dataDir, withLauncher())
    const launcher = join(dataDir, "agents", "bin", "yukioshi-sandbox-windows.exe")
    await writeFile(launcher, "damaged")
    await installEmbedded(dataDir, withLauncher())
    expect(await readFile(launcher)).toEqual(Buffer.from(launcherBytes))
  })

  test("refuses the start when the launcher inside the build does not match its checksum", async () => {
    await writeFile(launcherFile, "tampered")
    await expect(installEmbedded(dataDir, withLauncher())).rejects.toThrow(/launcher .* does not match its checksum/)
  })

  test("a build without a launcher unpacks none", async () => {
    await installEmbedded(dataDir, embedded())
    await expect(stat(join(dataDir, "agents", "bin", "yukioshi-sandbox-windows.exe"))).rejects.toThrow()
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
    await copyFile("/bin/sh", running)
    await ageFile(running)
    const child = await startCopy(running)
    try {
      await installEmbedded(dataDir, embedded())
      expect(await exists(running)).toBe(true)
    } finally {
      child.kill()
      await child.exited
    }
  })

  // Windows ignores the read-only mode of a folder, so the deletion cannot be made to fail there this way.
  test.skipIf(process.platform === "win32" || process.getuid?.() === 0)("keeps a copy that cannot be deleted, logs it and still starts", async () => {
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
    await copyFile("/bin/sh", running)
    await ageFile(running)
    const child = await startCopy(running)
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

describe("the background service's copy", () => {
  test("is kept by the cleanup until the service is removed", async () => {
    const target = await installEmbedded(dataDir, embedded())
    const binDir = join(dataDir, "agents", "bin")
    const service = join(binDir, "yukioshi-agentd-2222222222222222")
    await writeFile(service, "release the service starts")
    const twoHoursAgo = new Date(Date.now() - 2 * 60 * 60 * 1000)
    await utimes(service, twoHoursAgo, twoHoursAgo)
    const present = () => stat(service).then(() => true, () => false)

    await recordServiceProgram(dataDir, service)
    await removeOldCopies(dataDir, binDir, target, async () => [])
    expect(await present()).toBe(true)

    await recordServiceProgram(dataDir, undefined)
    await removeOldCopies(dataDir, binDir, target, async () => [])
    expect(await present()).toBe(false)
  })
})

describe("installLauncher", () => {
  const launcher = () => ({ file: sourceFile, sha256: digest })
  // Like Windows with a running program: it can be renamed, but not replaced.
  const busy = (target: string) => async (from: string, to: string) => {
    if (to === target && (await stat(to).then(() => true, () => false))) {
      throw Object.assign(new Error("access denied"), { code: "EPERM" })
    }
    await rename(from, to)
  }

  test("moves a running launcher aside and puts the checked copy in its place", async () => {
    const target = join(dataDir, LAUNCHER_NAME)
    await writeFile(target, "old release")
    await installLauncher(dataDir, launcher(), busy(target))
    expect(await readFile(target)).toEqual(Buffer.from(bytes))
    const moved = (await readdir(dataDir)).filter((name) => name.endsWith(".old"))
    expect(moved.length).toBe(1)
    expect(await readFile(join(dataDir, moved[0]!), "utf8")).toBe("old release")
    expect((await readdir(dataDir)).filter((name) => name.endsWith(".tmp"))).toEqual([])

    await installLauncher(dataDir, launcher())
    expect((await readdir(dataDir)).filter((name) => name.endsWith(".old"))).toEqual([])
  })

  test("is an error when the running launcher cannot be moved either", async () => {
    const target = join(dataDir, LAUNCHER_NAME)
    await writeFile(target, "old release")
    const refused = async () => {
      throw Object.assign(new Error("access denied"), { code: "EPERM" })
    }
    await expect(installLauncher(dataDir, launcher(), refused)).rejects.toThrow("Cannot write the Windows sandbox launcher")
    expect(await readFile(target, "utf8")).toBe("old release")
    expect((await readdir(dataDir)).filter((name) => name.endsWith(".tmp"))).toEqual([])
  })
})
