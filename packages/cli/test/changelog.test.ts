import { describe, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { renderHelp } from "./fixture/help"

describe.concurrent("changelog command", () => {
  test("is registered in root help and documents its argument", async () => {
    const root = await renderHelp(["--help"])
    const help = await renderHelp(["changelog", "--help"])
    expect(root.stdout).toContain("changelog")
    expect(help.exitCode).toBe(0)
    expect(help.stdout).toContain("Show where the release notes")
    expect(help.stdout).toContain("[<version>]")
  })

  test("prints the release page of the installed version without a network request", async () => {
    const result = await cli([])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain("Release notes for 0.0.0-beta-old: https://github.com/")
    expect(result.stdout).toContain("/releases/tag/v0.0.0-beta-old")
    expect(result.stdout).toContain("All releases: https://github.com/")
  })

  test("prints the list of releases for a build from source, which has no release number", async () => {
    const result = await cli([], "local")
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain("All releases: https://github.com/")
    expect(result.stdout).not.toContain("/releases/tag/")
  })

  test("accepts a version with a leading v", async () => {
    const result = await cli(["v1.2.3"])
    expect(result.exitCode).toBe(0)
    expect(result.stdout).toContain("Release notes for 1.2.3:")
    expect(result.stdout).toContain("/releases/tag/v1.2.3")
  })

  test("rejects a value that is not a version", async () => {
    const result = await cli(["not a version"])
    expect(result.exitCode).not.toBe(0)
    expect(result.stdout).not.toContain("/releases/tag/")
  })
})

async function cli(args: string[], installed = "0.0.0-beta-old") {
  const root = await mkdtemp(path.join(os.tmpdir(), "yukioshi-changelog-"))
  try {
    const child = Bun.spawn(
      [
        process.execPath,
        "--define",
        `YUKIOSHI_VERSION=${JSON.stringify(installed)}`,
        path.join(import.meta.dir, "fixture/changelog.ts"),
        ...args,
      ],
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
    return { stdout, stderr, exitCode }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
}
