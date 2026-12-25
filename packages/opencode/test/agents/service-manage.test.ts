import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "fs/promises"
import os from "os"
import path from "path"
import { carriedEnv } from "../../src/schedule/system"
import { SYSTEMD_UNIT_NAME, WINDOWS_TASK_NAME } from "../../src/agents/service"
import {
  installService,
  removeService,
  serviceStatus,
  servicePlan,
  stableProgram,
  type CommandResult,
  type ServiceContext,
} from "../../src/agents/service-manage"

type Responder = (argv: readonly string[]) => Partial<CommandResult> | undefined

// A fake system: records every command, and answers with the first matching responder, else success.
function fakeRunner(...responders: Responder[]) {
  const calls: string[][] = []
  const run = async (argv: readonly string[]): Promise<CommandResult> => {
    calls.push([...argv])
    for (const responder of responders) {
      const answer = responder(argv)
      if (answer) return { code: 0, stdout: "", stderr: "", ...answer }
    }
    return { code: 0, stdout: "", stderr: "" }
  }
  return { calls, run }
}

// Answers with `result` for any command whose words contain `words`.
const on = (words: string, result: Partial<CommandResult>): Responder => (argv) =>
  argv.join(" ").includes(words) ? result : undefined

let root: string

function context(platform: NodeJS.Platform, run: ServiceContext["run"], env: Record<string, string> = {}): ServiceContext {
  return {
    platform,
    home: path.join(root, "home"),
    env: { ...env },
    pathEnv: "/usr/bin:/bin",
    binary: platform === "win32" ? "C:\\yuki\\yukioshi.exe" : "/home/alice/.local/bin/yukioshi",
    stateDir: path.join(root, "state"),
    dataDir: path.join(root, "data"),
    uid: 501,
    user: "PC\\alice",
    run,
  }
}

function unitPath(ctx: ServiceContext) {
  return path.join(ctx.env.XDG_CONFIG_HOME || path.join(ctx.home, ".config"), "systemd", "user", SYSTEMD_UNIT_NAME)
}

beforeEach(async () => {
  root = await fs.mkdtemp(path.join(os.tmpdir(), "yuki-service-"))
})

afterEach(async () => {
  await fs.rm(root, { recursive: true, force: true })
})

describe("the plan", () => {
  test("says what is created, how to remove it, and that jobs are kept", () => {
    const plan = servicePlan(context("linux", fakeRunner().run)).join("\n")
    expect(plan).toContain(unitPath(context("linux", fakeRunner().run)))
    expect(plan).toContain("yukioshi agents service remove")
    expect(plan).toContain("Jobs and their data are not touched")
  })

  test("lists the carried setting names but never values", () => {
    const env = carriedEnv({ XDG_DATA_HOME: "/secret/place", OPENAI_API_KEY: "sk-test-123" })
    const plan = servicePlan(context("linux", fakeRunner().run, env)).join("\n")
    expect(plan).toContain("XDG_DATA_HOME")
    expect(plan).not.toContain("/secret/place")
    expect(plan).not.toContain("sk-test-123")
  })

  test("refuses an unsupported platform", () => {
    expect(() => servicePlan(context("freebsd", fakeRunner().run))).toThrow("not available on freebsd")
  })
})

describe("systemd install", () => {
  test("writes the unit owner-only, then reloads, enables and restarts it in that order", async () => {
    const fake = fakeRunner()
    const ctx = context("linux", fake.run)
    const lines = await installService(ctx)
    const file = unitPath(ctx)
    expect((await fs.stat(file)).mode & 0o777).toBe(0o600)
    expect(await fs.readFile(file, "utf8")).toContain("ExecStart=")
    expect(fake.calls.map((call) => call.slice(0, 4).join(" "))).toEqual([
      "systemctl --user is-enabled yukioshi-agents.service",
      "systemctl --user daemon-reload",
      "systemctl --user enable yukioshi-agents.service",
      "systemctl --user restart yukioshi-agents.service",
    ])
    expect(lines.join("\n")).toContain("loginctl enable-linger")
  })

  test("a failed enable removes the new unit and says why", async () => {
    const ctx = context("linux", fakeRunner(on("enable yukioshi-agents.service", { code: 1, stderr: "Failed to enable unit: bus gone" })).run)
    await expect(installService(ctx)).rejects.toThrow("Failed to enable unit: bus gone")
    await expect(fs.stat(unitPath(ctx))).rejects.toThrow()
  })

  test("a failed enable puts back the unit that was there before", async () => {
    const ctx = context("linux", fakeRunner(on("restart yukioshi-agents.service", { code: 1, stderr: "boom" })).run)
    await fs.mkdir(path.dirname(unitPath(ctx)), { recursive: true })
    await fs.writeFile(unitPath(ctx), "old unit\n")
    await expect(installService(ctx)).rejects.toThrow("boom")
    expect(await fs.readFile(unitPath(ctx), "utf8")).toBe("old unit\n")
  })

  test("a failure to put things back is reported along with the first failure", async () => {
    const ctx = context(
      "linux",
      fakeRunner(
        on("enable yukioshi-agents.service", { code: 1, stderr: "enable failed" }),
        on("disable", { code: 1, stderr: "disable failed" }),
      ).run,
    )
    const error = await installService(ctx).then(
      () => "",
      (caught: Error) => caught.message,
    )
    expect(error).toContain("enable failed")
    expect(error).toContain("Putting the earlier state back also failed")
    expect(error).toContain("disable failed")
  })
})

describe("systemd remove", () => {
  test("nothing to do when the unit is not there", async () => {
    const fake = fakeRunner()
    const lines = await removeService(context("linux", fake.run))
    expect(lines).toEqual(["The service is not installed. Nothing to remove."])
    expect(fake.calls).toEqual([])
  })

  test("a failed disable keeps the unit file so that remove can be run again", async () => {
    const ctx = context("linux", fakeRunner(on("disable --now", { code: 1, stderr: "no bus" })).run)
    await fs.mkdir(path.dirname(unitPath(ctx)), { recursive: true })
    await fs.writeFile(unitPath(ctx), "unit\n")
    await expect(removeService(ctx)).rejects.toThrow("no bus")
    expect(await fs.readFile(unitPath(ctx), "utf8")).toBe("unit\n")
  })

  test("removes the unit after disabling it, and keeps the data folder", async () => {
    const fake = fakeRunner()
    const ctx = context("linux", fake.run)
    await fs.mkdir(path.dirname(unitPath(ctx)), { recursive: true })
    await fs.writeFile(unitPath(ctx), "unit\n")
    await fs.mkdir(ctx.dataDir, { recursive: true })
    await fs.writeFile(path.join(ctx.dataDir, "keep.txt"), "jobs")
    const lines = await removeService(ctx)
    await expect(fs.stat(unitPath(ctx))).rejects.toThrow()
    expect(await fs.readFile(path.join(ctx.dataDir, "keep.txt"), "utf8")).toBe("jobs")
    expect(lines.join("\n")).toContain("Jobs and data are kept")
  })
})

describe("no secrets in the files", () => {
  test("a key in the environment never reaches the unit", async () => {
    const ctx = context("linux", fakeRunner().run, carriedEnv({ XDG_DATA_HOME: "/data", OPENAI_API_KEY: "sk-secret-value" }))
    await installService(ctx)
    const unit = await fs.readFile(unitPath(ctx), "utf8")
    expect(unit).toContain("XDG_DATA_HOME=/data")
    expect(unit).not.toContain("sk-secret-value")
    expect(unit).not.toContain("OPENAI_API_KEY")
  })
})

describe("status", () => {
  test("a stopped service is a status line, not an error", async () => {
    const ctx = context(
      "linux",
      fakeRunner(on("is-active", { code: 3, stdout: "inactive\n" }), on("is-enabled", { code: 1, stdout: "disabled\n" })).run,
    )
    const text = (await serviceStatus(ctx)).join("\n")
    expect(text).toContain("Installed: no")
    expect(text).toContain("systemd: enabled disabled, inactive.")
    expect(text).toContain("Backend running now for this data folder: no")
  })
})

describe("macOS LaunchAgent", () => {
  test("bootstraps a new agent when none is loaded", async () => {
    const fake = fakeRunner(on("print gui/501", { code: 1 }))
    const ctx = context("darwin", fake.run)
    await installService(ctx)
    const file = path.join(ctx.home, "Library", "LaunchAgents", "com.yukioshi.agents.plist")
    expect((await fs.stat(file)).mode & 0o777).toBe(0o600)
    expect(fake.calls.some((call) => call.includes("bootout"))).toBe(false)
    expect(fake.calls.at(-1)?.slice(0, 3).join(" ")).toBe("launchctl bootstrap gui/501")
  })

  test("boots out the loaded agent before it bootstraps the new one", async () => {
    const fake = fakeRunner(on("print gui/501", { code: 0 }))
    await installService(context("darwin", fake.run))
    const order = fake.calls.map((call) => call.slice(0, 2).join(" "))
    expect(order.indexOf("launchctl bootout")).toBeGreaterThan(-1)
    expect(order.indexOf("launchctl bootout")).toBeLessThan(order.lastIndexOf("launchctl bootstrap"))
  })

  test("a failed bootstrap puts the previous plist back", async () => {
    const ctx = context("darwin", fakeRunner(on("bootstrap", { code: 5, stderr: "Input/output error" })).run)
    const file = path.join(ctx.home, "Library", "LaunchAgents", "com.yukioshi.agents.plist")
    await fs.mkdir(path.dirname(file), { recursive: true })
    await fs.writeFile(file, "old plist")
    await expect(installService(ctx)).rejects.toThrow("Input/output error")
    expect(await fs.readFile(file, "utf8")).toBe("old plist")
  })

  test("remove reports a failed bootout and keeps the plist", async () => {
    const file = path.join(root, "home", "Library", "LaunchAgents", "com.yukioshi.agents.plist")
    await fs.mkdir(path.dirname(file), { recursive: true })
    await fs.writeFile(file, "plist")
    const ctx = context("darwin", fakeRunner(on("print gui/501", { code: 0 }), on("bootout", { code: 5, stderr: "busy" })).run)
    await expect(removeService(ctx)).rejects.toThrow("busy")
    expect(await fs.readFile(file, "utf8")).toBe("plist")
  })
})

describe("Windows task", () => {
  test("installs the launcher and the task, and deletes the temporary XML", async () => {
    const fake = fakeRunner()
    const ctx = context("win32", fake.run)
    await installService(ctx)
    const launcher = path.join(ctx.stateDir, "agents-service", "run.cmd")
    expect(await fs.readFile(launcher, "utf8")).toContain("agents service run")
    const create = fake.calls.find((call) => call.includes("/Create"))
    expect(create?.slice(0, 4)).toEqual(["schtasks", "/Create", "/TN", WINDOWS_TASK_NAME])
    await expect(fs.stat(path.join(ctx.stateDir, "agents-service", "task.xml"))).rejects.toThrow()
  })

  test("a refused task creation removes the new launcher", async () => {
    const ctx = context("win32", fakeRunner(on("/Create", { code: 1, stderr: "Access is denied." })).run)
    await expect(installService(ctx)).rejects.toThrow("Access is denied.")
    await expect(fs.stat(path.join(ctx.stateDir, "agents-service", "run.cmd"))).rejects.toThrow()
  })

  test("remove says nothing is installed when the task is not found", async () => {
    const lines = await removeService(context("win32", fakeRunner(on("/Query", { code: 1, stderr: "ERROR: The system cannot find the file specified." })).run))
    expect(lines).toEqual(["The service is not installed. Nothing to remove."])
  })

  test("remove reports a query failure that is not 'not found'", async () => {
    const ctx = context("win32", fakeRunner(on("/Query", { code: 5, stderr: "Access is denied." })).run)
    await expect(removeService(ctx)).rejects.toThrow("Access is denied.")
  })

  test("remove tolerates a task that is not running, then deletes it", async () => {
    const fake = fakeRunner(on("/End", { code: 1, stderr: "The task is not running." }))
    await removeService(context("win32", fake.run))
    expect(fake.calls.some((call) => call.includes("/Delete"))).toBe(true)
  })
})

describe("the program that the service starts", () => {
  test("a path outside a Homebrew Cellar is used as it is", () => {
    expect(stableProgram("/usr/local/bin/yukioshi", () => "")).toBe("/usr/local/bin/yukioshi")
  })

  test("a Cellar path is replaced by the stable link when it leads to the same file", () => {
    const execPath = "/opt/homebrew/Cellar/yukioshi/0.4.2/bin/yukioshi"
    const resolve = (file: string) => (file.endsWith("bin/yukioshi") ? "/opt/homebrew/Cellar/yukioshi/0.4.2/bin/yukioshi" : file)
    expect(stableProgram(execPath, resolve)).toBe("/opt/homebrew/bin/yukioshi")
  })

  test("a Cellar path without a matching link is refused with the fix", () => {
    const execPath = "/opt/homebrew/Cellar/yukioshi/0.4.2/bin/yukioshi"
    expect(() =>
      stableProgram(execPath, () => {
        throw new Error("ENOENT")
      }),
    ).toThrow("Link it as /opt/homebrew/bin/yukioshi first")
  })
})
