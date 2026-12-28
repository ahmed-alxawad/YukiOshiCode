import { describe, expect, test } from "bun:test"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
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
    await Promise.all([folders.cwd, folders.paths.config, folders.paths.state].map((dir) => Bun.write(path.join(dir, ".keep"), "")))
    await run(folders)
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}

const tools = (name: string) => `/usr/bin/${name}`

describe("doctor", () => {
  test("reports a provider key from the environment without its value", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({ ...folders, env: { OPENAI_API_KEY: "secret-value" }, platform: "linux", command: tools })
      expect(report.checks.find((check) => check.name === "provider keys")?.status).toBe("ok")
      expect(JSON.stringify(report)).not.toContain("secret-value")
    })
  })

  test("says where it looks for a provider key when none is found", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      const check = report.checks.find((item) => item.name === "provider keys")
      expect(check?.status).toBe("problem")
      expect(check?.detail).toContain("environment or config")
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
        JSON.stringify({ sandbox: { enabled: true }, shell_options: { backend: "ssh", ssh: { host: "nowhere.invalid" } } }),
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
      await writeFile(path.join(folders.cwd, "yukioshi.json"), JSON.stringify({ provider: { openai: { apiKey: "file-secret" } } }))
      const report = await runDoctor({ ...folders, env: {}, platform: "linux", command: tools })
      expect(report.checks.find((check) => check.name === "provider keys")?.status).toBe("ok")
      expect(JSON.stringify(report)).not.toContain("file-secret")
    })
  })

  test("fails when no key, no tool and no writable state folder are found", async () => {
    await withFolders(async (folders) => {
      const report = await runDoctor({
        ...folders,
        paths: { ...folders.paths, state: path.join(folders.paths.state, "missing") },
        env: {},
        platform: "linux",
        command: () => null,
      })
      expect(report.ok).toBe(false)
      expect(report.checks.find((check) => check.name === "git")?.status).toBe("problem")
      expect(report.checks.find((check) => check.name === "writable state")?.status).toBe("problem")
    })
  })

  test("marks a provider host that answers with a server error, and one that cannot be reached", async () => {
    await withFolders(async (folders) => {
      const base = { ...folders, env: { ANTHROPIC_API_KEY: "present" }, platform: "linux" as const, command: tools, network: true }
      const failing = await runDoctor({ ...base, fetch: async () => new Response("", { status: 500 }) })
      expect(failing.checks.find((check) => check.name === "network")?.status).toBe("problem")
      const unreachable = await runDoctor({ ...base, fetch: () => Promise.reject(new Error("offline")) })
      expect(unreachable.checks.find((check) => check.name === "network")?.status).toBe("problem")
    })
  })
})
