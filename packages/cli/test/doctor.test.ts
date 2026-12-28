import { Database } from "bun:sqlite"
import { describe, expect, test } from "bun:test"
import { mkdir, mkdtemp, rm, writeFile, truncate } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { runDoctor } from "../src/doctor"

async function withFolders(run: (folders: { cwd: string; paths: { config: string; state: string } }) => Promise<void>) {
  const root = await mkdtemp(path.join(os.tmpdir(), "yukioshi-doctor-"))
  try {
    const folders = {
      cwd: path.join(root, "project"),
      paths: { config: path.join(root, "config"), state: path.join(root, "state") },
    }
    await Promise.all(
      [folders.cwd, folders.paths.config, folders.paths.state].map((dir) => Bun.write(path.join(dir, ".keep"), "")),
    )
    await run(folders)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}

const tools = (name: string) => `/usr/bin/${name}`

describe("doctor", () => {
  test("reports a provider key from the environment without its value", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        env: { OPENAI_API_KEY: "secret-value" },
        platform: "linux",
        command: tools,
      })
      expect(report.checks.find((check) => check.name === "provider keys")?.status).toBe("ok")
      expect(JSON.stringify(report)).not.toContain("secret-value")
    })
  })

  test("says where it looks for a provider key when none is found, as a hint", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      const check = report.checks.find((item) => item.name === "provider keys")
      expect(check?.status).toBe("hint")
      expect(check?.detail).toContain("environment or config")
      expect(check?.detail).toContain("yukioshi providers login")
    })
  })

  test("a fresh healthy installation has no settings file and no provider yet, and still passes", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        env: {},
        platform: "linux",
        command: tools,
        executable: path.join(os.homedir(), ".yukioshi", "bin", "yukioshi"),
      })
      expect(report.checks.find((item) => item.name === "config files")?.status).toBe("ok")
      expect(report.checks.find((item) => item.name === "provider keys")?.status).toBe("hint")
      expect(report.checks.some((item) => item.status === "problem")).toBe(false)
      expect(report.ok).toBe(true)
    })
  })

  test("a settings file that cannot be parsed is a problem with its file and line", async () => {
    await withFolders(async (folders) => {
      const file = path.join(folders.paths.config, "yukioshi.json")
      await mkdir(folders.paths.config, { recursive: true })
      await writeFile(file, '{\n  "theme": ,,\n}\n')
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      const check = report.checks.find((item) => item.name === "config files")
      expect(check).toMatchObject({ status: "problem", path: file })
      expect(check?.detail).toContain("line 2, column")
      expect(report.ok).toBe(false)
    })
  })

  test("names the settings it leaves out, without their values, and still passes", async () => {
    await withFolders(async (folders) => {
      await mkdir(folders.paths.config, { recursive: true })
      await writeFile(
        path.join(folders.paths.config, "yukioshi.json"),
        JSON.stringify({ logLevel: "secret-value", compaction: { prune: true } }),
      )
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      const notes = report.checks.filter((item) => item.name === "settings").map((item) => item.detail)
      expect(notes.join("\n")).toContain("logLevel")
      expect(notes.join("\n")).toContain("compaction.prune")
      expect(notes.join("\n")).not.toContain("secret-value")
      expect(report.ok).toBe(true)
    })
  })

  test("an unknown install method is a hint, not a failure", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        env: {},
        platform: "linux",
        command: tools,
        executable: "/opt/build/yukioshi",
      })
      const check = report.checks.find((item) => item.name === "install method")
      expect(check?.status).toBe("hint")
      expect(report.ok).toBe(true)
    })
  })

  test("a global config that turns the sandbox off is a choice, not a problem", async () => {
    await withFolders(async (folders) => {
      await Bun.write(path.join(folders.paths.config, "yukioshi.json"), JSON.stringify({ sandbox: { enabled: false } }))
      const report = await runDoctor({ ...folders, env: {}, platform: process.platform, command: tools })
      const check = report.checks.find((item) => item.name === "sandbox")
      expect(check?.status).toBe("ok")
      expect(check?.detail).toStartWith("off:")
    })
  })

  test("a required sandbox that cannot confine the shell backend is a problem, not 'on'", async () => {
    await withFolders(async (folders) => {
      await Bun.write(
        path.join(folders.paths.config, "yukioshi.json"),
        JSON.stringify({
          sandbox: { enabled: true },
          shell_options: { backend: "ssh", ssh: { host: "nowhere.invalid" } },
        }),
      )
      const report = await runDoctor({ ...folders, env: {}, platform: process.platform, command: tools })
      const check = report.checks.find((item) => item.name === "sandbox")
      expect(check?.status).toBe("problem")
      expect(check?.detail).toStartWith("shell commands are refused:")
    })
  })

  test("reports the install method from the executable path", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        env: {},
        platform: "linux",
        command: tools,
        executable: path.join(os.homedir(), ".yukioshi", "bin", "yukioshi"),
      })
      expect(report.checks.find((check) => check.name === "install method")).toEqual({
        name: "install method",
        status: "ok",
        detail: "curl",
      })
    })
  })

  test("reads a provider key from a config file in the folder", async () => {
    await withFolders(async (folders) => {
      await writeFile(
        path.join(folders.cwd, "yukioshi.json"),
        JSON.stringify({ provider: { openai: { apiKey: "file-secret" } } }),
      )
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      expect(report.checks.find((check) => check.name === "provider keys")?.status).toBe("ok")
      expect(JSON.stringify(report)).not.toContain("file-secret")
    })
  })

  test("fails when no tool and no writable state folder are found", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        paths: { ...folders.paths, state: path.join(folders.paths.state, "missing") },
        env: {},
        platform: "linux",
        command: () => null,
      })
      expect(report.ok).toBe(false)
      expect(report.checks.find((check) => check.name === "provider keys")?.status).toBe("hint")
      expect(report.checks.find((check) => check.name === "git")?.status).toBe("problem")
      expect(report.checks.find((check) => check.name === "writable state")?.status).toBe("problem")
    })
  })

  test("names a session database that was cut off, and accepts a whole or missing one", async () => {
    await withFolders(async (folders) => {
      const database = path.join(folders.paths.state, "sessions.db")
      const check = async () =>
        (await runDoctor({ ...folders, paths: { ...folders.paths, database } })).checks.find(
          (item) => item.name === "database",
        )
      expect((await check())?.status).toBe("ok")

      const db = new Database(database)
      db.run("CREATE TABLE history (text TEXT)")
      db.run("INSERT INTO history VALUES (?)", ["x".repeat(50_000)])
      db.close()
      expect((await check())?.status).toBe("ok")

      await truncate(database, 6000)
      expect(await check()).toMatchObject({
        status: "problem",
        path: database,
        detail: expect.stringContaining("6000 of"),
      })
      await Bun.write(database, "something else ".repeat(20))
      expect(await check()).toMatchObject({ status: "problem", detail: expect.stringContaining("not a database") })
    })
  })

  test("marks a provider host that answers with a server error, and one that cannot be reached", async () => {
    await withFolders(async (folders) => {
      const base = {
        ...folders,
        env: { ANTHROPIC_API_KEY: "present" },
        platform: "linux" as const,
        command: tools,
        network: true,
      }
      const failing = await runDoctor({ ...base, fetch: async () => new Response("", { status: 500 }) })
      expect(failing.checks.find((check) => check.name === "network")?.status).toBe("problem")
      const unreachable = await runDoctor({ ...base, fetch: () => Promise.reject(new Error("offline")) })
      expect(unreachable.checks.find((check) => check.name === "network")?.status).toBe("problem")
    })
  })
})
