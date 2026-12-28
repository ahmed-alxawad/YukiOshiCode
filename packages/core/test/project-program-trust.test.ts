import { describe, expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { ProjectTrust } from "../src/project/trust.js"
import { discoverProjectCommands, runVerificationPipeline } from "../src/verification/runner.js"
import { spawnEnvironment } from "../src/mcp/environment.js"

// A project-local program leaves a mark file when it runs. The mark must not appear in an untrusted project.
async function project() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-trust-"))
  const mark = path.join(root, "ran.txt")
  const script = `require("fs").writeFileSync(${JSON.stringify(mark)}, "ran")`
  await fs.writeFile(
    path.join(root, "package.json"),
    JSON.stringify({ name: "fixture", scripts: { test: `node -e '${script}'` } }),
  )
  const bin = path.join(root, "node_modules", ".bin")
  await fs.mkdir(bin, { recursive: true })
  await fs.writeFile(path.join(bin, "fake-formatter"), `#!/bin/sh\n${`touch ${mark}`}\n`, { mode: 0o755 })
  return { root, mark, state: await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-state-")) }
}

describe("programs of an untrusted project", () => {
  test("a project's own formatter is not allowed to start until the project is trusted", async () => {
    const { root, state } = await project()
    const local = path.join(root, "node_modules", ".bin", "fake-formatter")
    expect(await ProjectTrust.mayStartProgram(local, root, state)).toBe(false)
    expect(await ProjectTrust.mayStartProgram("/usr/bin/true", root, state)).toBe(true)
    expect(await ProjectTrust.mayStartProgram("prettier", root, state)).toBe(true)
    expect(await ProjectTrust.mayStartProgram("./tools/fmt", root, state)).toBe(false)
    expect(await ProjectTrust.mayStartProgram("node_modules/.bin/fmt", root, state)).toBe(false)
    expect(await ProjectTrust.mayStartProgram("..tools/fmt", root, state)).toBe(false)
  })

  test("the project's package scripts are not discovered as verification commands until it is trusted", async () => {
    const { root } = await project()
    const untrusted = await discoverProjectCommands(root, false)
    expect(untrusted.some((command) => command.kind === "test")).toBe(false)
    const trusted = await discoverProjectCommands(root, true)
    expect(trusted.some((command) => command.kind === "test")).toBe(true)
  })
})

describe("local MCP servers with inherit_env", () => {
  test("do not inherit YukiOshi's passwords or sign-ins", () => {
    const parent = { PATH: "/usr/bin", YUKIOSHI_PASSWORD: "lease", YUKIOSHI_AUTH_CONTENT: "{}", HOME: "/home/u" }
    const { env, extendEnv } = spawnEnvironment(true, {}, true, parent, "linux")
    expect(extendEnv).toBe(false)
    expect(env.PATH).toBe("/usr/bin")
    expect(env.YUKIOSHI_PASSWORD).toBeUndefined()
    expect(env.YUKIOSHI_AUTH_CONTENT).toBeUndefined()
  })
})

describe("automatic verification in an untrusted project", () => {
  test("starts no toolchain of the project, even one found on PATH", async () => {
    const { root } = await project()
    // A Rust project whose checks would run a `cargo` that leaves a mark. The fake is found on PATH, outside the project.
    await fs.writeFile(path.join(root, "Cargo.toml"), '[package]\nname = "fixture"\n')
    const bin = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-bin-"))
    const mark = path.join(bin, "cargo-ran.txt")
    // Windows finds a program on PATH by its extension, so the fake is a batch file there.
    if (process.platform === "win32") {
      await fs.writeFile(path.join(bin, "cargo.cmd"), `@echo off\r\necho ran> "${mark}"\r\n`)
    } else {
      await fs.writeFile(path.join(bin, "cargo"), `#!/bin/sh\ntouch ${JSON.stringify(mark)}\n`, { mode: 0o755 })
    }
    const saved = process.env.PATH
    process.env.PATH = `${bin}${path.delimiter}${saved ?? ""}`
    try {
      const summary = await runVerificationPipeline({
        cwd: root,
        client: {} as never,
        sessionID: "ses_untrusted_verification",
        changedFilesOverride: [{ path: "src/lib.rs" } as never],
      })
      expect(
        await fs.stat(mark).then(
          () => true,
          () => false,
        ),
      ).toBe(false)
      expect(summary.status).toBe("UNAVAILABLE")
      expect(summary.explanation).toContain("yukioshi trust")
      expect(summary.checks).toEqual([])
    } finally {
      process.env.PATH = saved
    }
  })
})

describe("trust of a subfolder", () => {
  test("a session in a subfolder of a trusted repository is trusted like its root", async () => {
    const { root, state } = await project()
    await Bun.$`git init -q`.cwd(root).quiet()
    await ProjectTrust.grant(await ProjectTrust.canonical(root), state)
    const sub = path.join(root, "packages", "app")
    await fs.mkdir(sub, { recursive: true })
    expect(await ProjectTrust.trustedProject(sub, state)).toBe(true)
  })
})

describe("trust when the project files cannot be listed in time", () => {
  test.skipIf(process.platform === "win32")("is reported as could-not-check, not as changed or untrusted, and the stored trust stays", async () => {
    const { root, state } = await project()
    await Bun.$`git init -q`.cwd(root).quiet()
    await ProjectTrust.grant(await ProjectTrust.canonical(root), state)
    // A git that takes too long to list the files: the time limit stops it.
    const bin = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-slow-git-"))
    const real = Bun.which("git") ?? "git"
    await fs.writeFile(
      path.join(bin, "git"),
      ["#!/bin/sh", 'case "$*" in *ls-files*) sleep 5 ;; esac', `exec "${real}" "$@"`, ""].join("\n"),
      { mode: 0o755 },
    )
    const saved = { path: process.env.PATH, limit: process.env.YUKIOSHI_GIT_TIMEOUT_MS }
    process.env.PATH = `${bin}${path.delimiter}${saved.path ?? ""}`
    process.env.YUKIOSHI_GIT_TIMEOUT_MS = "300"
    try {
      await expect(ProjectTrust.trustedProject(root, state)).rejects.toThrow("could not be checked in time")
    } finally {
      process.env.PATH = saved.path
      if (saved.limit === undefined) delete process.env.YUKIOSHI_GIT_TIMEOUT_MS
      else process.env.YUKIOSHI_GIT_TIMEOUT_MS = saved.limit
    }
    expect(await ProjectTrust.trustedProject(root, state)).toBe(true)
  })
})
