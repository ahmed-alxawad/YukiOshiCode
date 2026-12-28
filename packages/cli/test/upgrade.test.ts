import { describe, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { renderHelp } from "./fixture/help"

describe.concurrent("upgrade command", () => {
  test("is registered in root help and documents its options", async () => {
    const root = await renderHelp(["--help"])
    const help = await renderHelp(["upgrade", "--help"])
    expect(root.exitCode).toBe(0)
    expect(root.stdout).toContain("upgrade")
    expect(help.exitCode).toBe(0)
    expect(help.stdout).toContain("[<target>]")
    expect(help.stdout).toContain("--method")
    expect(help.stdout).toContain("-m")
    expect(help.stdout).toContain("--check")
  })

  test("--check prints the current and newest version and installs nothing", async () => {
    const result = await cli(["--check"])
    expect(result.exitCode).toBe(0)
    expect(result.events).toEqual(["latest"])
    expect(result.stdout).toContain("Current: 0.0.0-beta-old")
    expect(result.stdout).toContain("Newest: 0.0.0-beta-new")
    expect(result.stdout).toContain("Update available")
    expect(result.stdout).not.toContain("Upgrade complete")
  })

  test("--check says so when the installed version is the newest", async () => {
    const result = await cli(["--check"], { UPGRADE_TEST_LATEST: "v0.0.0-beta-old" })
    expect(result.exitCode).toBe(0)
    expect(result.events).toEqual(["latest"])
    expect(result.stdout).toContain("Newest: 0.0.0-beta-old")
    expect(result.stdout).toContain("Up to date")
  })

  test("--check offers no update to a version newer than the newest release", async () => {
    const result = await cli(["--check"], { UPGRADE_TEST_LATEST: "v0.4.2" }, "fixture/upgrade.ts", "0.5.0")
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain("newer than the newest release")
    expect(result.stdout).not.toContain("Update available")
  })

  test("installs an older version only when it is named", async () => {
    const kept = await cli([], { UPGRADE_TEST_LATEST: "v0.4.2" }, "fixture/upgrade.ts", "0.5.0")
    expect(kept.exitCode).toBe(0)
    expect(kept.events).toEqual(["method", "latest"])
    expect(kept.stdout).toContain("newer than the newest release")
    const named = await cli(["0.4.2"], {}, "fixture/upgrade.ts", "0.5.0")
    expect(named.exitCode).toBe(0)
    expect(named.stdout).toContain("Upgrade complete")
  })

  test("--check reports a failed lookup without installing", async () => {
    const result = await cli(["--check"], { UPGRADE_TEST_LATEST_ERROR: "1" })
    expect(result.exitCode).toBe(1)
    expect(result.events).toEqual(["latest"])
  })

  test("detects the installation method and resolves the latest version", async () => {
    const result = await cli([])
    expect(result.exitCode).toBe(0)
    expect(result.events).toEqual(["method", "latest", { method: "curl", version: "0.0.0-beta-new" }])
    expect(result.stdout).toContain("Upgrade complete")
  })

  test("accepts an explicit version and method without detection or a version lookup", async () => {
    const result = await cli(["v0.0.0-beta-target", "-m", "curl"])
    expect(result.exitCode).toBe(0)
    expect(result.events).toEqual([{ method: "curl", version: "v0.0.0-beta-target" }])
    expect(result.stdout).toContain("0.0.0-beta-old → 0.0.0-beta-target")
  })

  test("skips the already installed version", async () => {
    const result = await cli(["v0.0.0-beta-old"])
    expect(result.exitCode).toBe(0)
    expect(result.events).toEqual(["method"])
    expect(result.stdout).toContain("already installed")
  })

  test("requires an explicit method when detection fails", async () => {
    const result = await cli([], { UPGRADE_TEST_METHOD: "unknown" })
    expect(result.exitCode).toBe(1)
    expect(result.events).toEqual(["method"])
    expect(result.stdout).toContain("Pass --method")
  })

  test("rejects unsupported methods before attempting an upgrade", async () => {
    const result = await cli(["--method", "npm"])
    expect(result.exitCode).not.toBe(0)
    expect(result.events).toEqual([])
  })

  test("reports version lookup failures without installing", async () => {
    const result = await cli([], { UPGRADE_TEST_LATEST_ERROR: "1" })
    expect(result.exitCode).toBe(1)
    expect(result.events).toEqual(["method", "latest"])
    expect(result.stdout).toContain("Update check failed")
  })

  test("reports installation failures with a nonzero exit code", async () => {
    const result = await cli([], { UPGRADE_TEST_INSTALL_ERROR: "1" })
    expect(result.exitCode).toBe(1)
    expect(result.stdout).toContain("Upgrade failed")
    expect(result.stdout).toContain("Permission denied")
    expect(result.stdout).not.toContain("Upgrade complete")
  })
})

async function cli(
  args: string[],
  env: Record<string, string> = {},
  entry = "fixture/upgrade.ts",
  version = "0.0.0-beta-old",
) {
  const root = await mkdtemp(path.join(os.tmpdir(), "opencode-upgrade-"))
  try {
    const child = Bun.spawn(
      [process.execPath, "--define", `YUKIOSHI_VERSION="${version}"`, path.join(import.meta.dir, entry), ...args],
      {
        cwd: path.join(import.meta.dir, ".."),
        env: {
          ...process.env,
          YUKIOSHI_TEST_HOME: root,
          XDG_DATA_HOME: path.join(root, "data"),
          XDG_CONFIG_HOME: path.join(root, "config"),
          XDG_CACHE_HOME: path.join(root, "cache"),
          XDG_STATE_HOME: path.join(root, "state"),
          YUKIOSHI_DISABLE_AUTOUPDATE: "1",
          ...env,
        },
        stdout: "pipe",
        stderr: "pipe",
      },
    )
    const [stdout, stderr, exitCode] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ])
    const events = stdout
      .split("\n")
      .filter((line) => line.startsWith("EVENT "))
      .map((line) => JSON.parse(line.slice(6)))
    expect(await Bun.file(path.join(root, "state", "yukioshi", "service-local.json")).exists()).toBe(false)
    return { stdout, stderr, exitCode, events }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}
