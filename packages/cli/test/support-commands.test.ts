import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { renderHelp } from "./fixture/help"

// Windows ignores the 0600 mode. A private file there is one inside the user's profile, which keeps the access rights of its folder.
async function assertPrivate(file: string) {
  if (process.platform !== "win32") return expect((await fs.stat(file)).mode & 0o777).toBe(0o600)
  const real = path.win32.resolve(await fs.realpath(file)).toLowerCase()
  const profile = path.win32.resolve(await fs.realpath(os.homedir())).toLowerCase()
  const relative = path.win32.relative(profile, real)
  expect(relative !== "" && !relative.startsWith("..") && !path.win32.isAbsolute(relative)).toBe(true)
}

// Fake keys: they only have to look like secrets to the redaction; they are never real.
const FAKE_KEY = "FAKEKEY-TEST-0000000000001"
const FAKE_SK = "sk-FAKEKEY00000000000000000000000002"

async function cli(args: string[], env: Record<string, string>, stdin: "ignore" | "pipe" = "ignore") {
  const child = Bun.spawn([process.execPath, "run", path.join(import.meta.dir, "../src/index.ts"), ...args], {
    cwd: path.join(import.meta.dir, ".."),
    env: { ...process.env, ...env },
    stdin,
    stdout: "pipe",
    stderr: "pipe",
  })
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { stdout, stderr, exitCode }
}

// The source run is on the local channel, so the log is yukioshi-local.log under the data folder.
function logFileOf(env: Record<string, string>) {
  return path.join(env.XDG_DATA_HOME!, "yukioshi", "log", "yukioshi-local.log")
}

async function sandbox() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-support-"))
  const env = {
    HOME: path.join(root, "home"),
    XDG_DATA_HOME: path.join(root, "data"),
    XDG_CONFIG_HOME: path.join(root, "config"),
    XDG_CACHE_HOME: path.join(root, "cache"),
    XDG_STATE_HOME: path.join(root, "state"),
  }
  return { root, env }
}

describe("support commands", () => {
  test("are listed in help with their descriptions", async () => {
    const [status, logs, dump, bug] = await Promise.all([
      renderHelp(["status", "--help"]),
      renderHelp(["logs", "--help"]),
      renderHelp(["dump", "--help"]),
      renderHelp(["bug-report", "--help"]),
    ])
    expect(status.exitCode).toBe(0)
    expect(status.stdout).toContain("starts nothing")
    expect(logs.stdout).toContain("--lines")
    expect(logs.stdout).toContain("yukioshi-<channel>.log")
    expect(dump.stdout).toContain("nothing is sent anywhere")
    expect(bug.stdout).toContain("--yes")
  }, 120_000)

  test("status reads only and reports the service as stopped", async () => {
    const box = await sandbox()
    try {
      const result = await cli(["status"], box.env)
      expect(result.exitCode).toBe(0)
      expect(result.stdout).toContain("yukioshi version:")
      expect(result.stdout).toContain("background service: stopped")
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }, 120_000)

  test("logs and dump show the tail with planted fake keys masked and files private to the user", async () => {
    const box = await sandbox()
    try {
      const logPath = logFileOf(box.env)
      await fs.mkdir(path.dirname(logPath), { recursive: true })
      await fs.writeFile(
        logPath,
        ["first line", `provider api_key=${FAKE_KEY}`, `request used ${FAKE_SK} here`, "last line"].join("\n") + "\n",
      )

      const logs = await cli(["logs", "--lines", "3"], box.env)
      expect(logs.exitCode).toBe(0)
      expect(logs.stdout).toContain("last line")
      expect(logs.stdout).not.toContain("first line")
      expect(logs.stdout).not.toContain(FAKE_KEY)
      expect(logs.stdout).not.toContain(FAKE_SK)

      const out = path.join(box.root, "dump.txt")
      const dump = await cli(["dump", "--out", out], box.env)
      expect(dump.exitCode).toBe(0)
      const text = await fs.readFile(out, "utf8")
      expect(text).toContain("last line")
      expect(text).not.toContain(FAKE_KEY)
      expect(text).not.toContain(FAKE_SK)
      await assertPrivate(out)
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }, 120_000)

  // A made-up key: only its shape matters to the redaction.
  const KEY = ["-----BEGIN PRIVATE KEY-----", "MIIFAKEbody/aaaa+1111", "MIIFAKEbody/bbbb+2222", "-----END PRIVATE KEY-----"]

  async function logsOf(content: string, args: string[] = []) {
    const box = await sandbox()
    try {
      const logPath = logFileOf(box.env)
      await fs.mkdir(path.dirname(logPath), { recursive: true })
      await fs.writeFile(logPath, content)
      return await cli(["logs", ...args], box.env)
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }

  test("logs masks a private key that spans several lines", async () => {
    const result = await logsOf(["first", ...KEY, "last line"].join("\n") + "\n")
    expect(result.stdout).toContain("last line")
    expect(result.stdout).not.toContain("MIIFAKEbody")
  }, 120_000)

  test("logs masks a key whose first line is above the lines shown", async () => {
    const result = await logsOf([...KEY, "last line"].join("\n") + "\n", ["--lines", "3"])
    expect(result.stdout).toContain("last line")
    expect(result.stdout).not.toContain("MIIFAKEbody")
  }, 120_000)

  test("logs drops the rest of a key that the read limit cut", async () => {
    // Only the last 1 MiB is read: the padding puts the BEGIN line just before it.
    const after = [...KEY.slice(1), "last line"].join("\n") + "\n"
    const filler = ("x".repeat(1023) + "\n").repeat(1023)
    const rest = 1024 * 1024 - after.length - filler.length
    const content = KEY[0] + "\n" + "cut\n" + after + filler + "y".repeat(rest - 1) + "\n"
    const result = await logsOf(content, ["--lines", "100000"])
    expect(result.stdout).toContain("last line")
    expect(result.stdout).not.toContain("MIIFAKEbody")
  }, 120_000)

  test("dump and bug-report write ~ for the home folder", async () => {
    const box = await sandbox()
    try {
      const home = path.join(box.root, "home", "fake-account")
      const env = { ...box.env, HOME: home, YUKIOSHI_TEST_HOME: home }
      const logPath = logFileOf(env)
      await fs.mkdir(path.dirname(logPath), { recursive: true })
      await fs.writeFile(logPath, `opened ${home}/project/file.ts\n`)
      for (const args of [["dump", "--out", path.join(box.root, "dump.txt")], ["bug-report", "--yes"]]) {
        const result = await cli(args, env)
        expect(result.exitCode).toBe(0)
        const text = await fs.readFile(result.stdout.match(/: (\S+)\s*$/m)![1]!, "utf8")
        expect(text).toContain("opened ~/project/file.ts")
        expect(text).not.toContain("fake-account")
      }
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }, 120_000)

  test("bug-report writes nothing without a terminal and without --yes", async () => {
    const box = await sandbox()
    try {
      const result = await cli(["bug-report"], box.env)
      expect(result.exitCode).toBe(2)
      expect(result.stderr).toContain("pass --yes")
      await expect(fs.access(path.join(box.env.XDG_STATE_HOME!, "yukioshi", "diagnostics"))).rejects.toThrow()
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }, 120_000)

  test("bug-report --yes writes one private redacted file", async () => {
    const box = await sandbox()
    try {
      const logPath = logFileOf(box.env)
      await fs.mkdir(path.dirname(logPath), { recursive: true })
      await fs.writeFile(logPath, `token=${FAKE_KEY}\n`)

      const result = await cli(["bug-report", "--yes"], box.env)
      expect(result.exitCode).toBe(0)
      const written = result.stdout.match(/: (\S+)\s*$/m)?.[1]!
      const text = await fs.readFile(written, "utf8")
      expect(text).toContain("diagnostic report")
      expect(text).not.toContain(FAKE_KEY)
      await assertPrivate(written)
    } finally {
      await fs.rm(box.root, { recursive: true, force: true })
    }
  }, 120_000)
})
