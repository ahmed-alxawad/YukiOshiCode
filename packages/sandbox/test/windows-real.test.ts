import { afterAll, describe, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { confineWith } from "../src/backend"
import { shellProfile } from "../src/policy"
import { releaseLeftovers, windows } from "../src/windows"
import { sandboxed } from "./fixtures/windows-sandboxed"

// The launcher with the real helper program, on Windows only. The workflow builds the helper and
// names it in YUKIOSHI_SANDBOX_WINDOWS_PATH. Other test runs have no helper program and skip these.
const onWindows = process.platform === "win32" && !!process.env.YUKIOSHI_SANDBOX_WINDOWS_PATH
const TIMEOUT = 300_000

const roots: string[] = []
function fixture() {
  const root = mkdtempSync(path.join(os.homedir(), "yk-launcher-"))
  roots.push(root)
  const project = path.join(root, "project")
  const outside = path.join(root, "outside")
  mkdirSync(project)
  mkdirSync(outside)
  return { root, project, outside }
}
afterAll(() => {
  for (const root of roots) rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 })
}, TIMEOUT)

function labelled(folder: string) {
  const result = Bun.spawnSync(["icacls", folder])
  expect(result.exitCode).toBe(0)
  return result.stdout.toString().includes("Mandatory Label")
}

async function until(check: () => boolean) {
  for (let tries = 0; tries < 600 && !check(); tries++) await Bun.sleep(100)
  return check()
}

function session(root: string, mode: "once" | "stay") {
  return Bun.spawn([process.execPath, path.join(import.meta.dir, "fixtures/windows-session.ts"), root, mode], {
    stdout: "pipe",
    stderr: "inherit",
    env: process.env,
  })
}

async function ran(child: ReturnType<typeof session>) {
  let output = ""
  const reader = child.stdout.getReader()
  while (!output.includes("ran")) {
    const chunk = await reader.read()
    if (chunk.done) throw new Error(`the session ran nothing: ${output}`)
    output += new TextDecoder().decode(chunk.value)
  }
}

describe.skipIf(!onWindows)("the launcher on Windows", () => {
  for (const shell of ["cmd.exe", "powershell.exe", "pwsh.exe"])
    test(
      `writes in the project and nowhere else with ${shell}`,
      async () => {
        const { root, project, outside } = fixture()
        const inside = await sandboxed(project, root, shell, "echo x > made.txt")
        expect(inside.stderr.toString()).toBe("")
        expect(existsSync(path.join(project, "made.txt"))).toBe(true)
        await sandboxed(project, root, shell, `echo x > "${path.join(outside, "made.txt")}"`)
        expect(existsSync(path.join(outside, "made.txt"))).toBe(false)
      },
      TIMEOUT,
    )

  test(
    "another session that ends leaves this one's labels alone and takes its own along",
    async () => {
      const mine = fixture()
      const other = fixture()
      expect((await sandboxed(mine.project, mine.root, "cmd.exe", "echo x> made")).exitCode).toBe(0)
      const child = session(other.root, "once")
      // It ends by itself: the hold does not keep the program running.
      expect(await child.exited).toBe(0)
      expect(await until(() => !labelled(other.project))).toBe(true)
      expect(labelled(mine.project)).toBe(true)
    },
    TIMEOUT,
  )

  test(
    "a killed session loses its labels",
    async () => {
      const { root, project } = fixture()
      const child = session(root, "stay")
      await ran(child)
      expect(labelled(project)).toBe(true)
      child.kill(9)
      await child.exited
      expect(await until(() => !labelled(project))).toBe(true)
    },
    TIMEOUT,
  )

  test(
    "the next start cleans up when the hold was killed as well",
    async () => {
      const { root, project } = fixture()
      const child = session(root, "stay")
      await ran(child)
      expect(Bun.spawnSync(["taskkill", "/T", "/F", "/PID", String(child.pid)]).exitCode).toBe(0)
      await child.exited
      releaseLeftovers()
      expect(await until(() => !labelled(project))).toBe(true)
    },
    TIMEOUT,
  )
})

// bun and pnpm hard-link installed files to a cache that all projects share.
describe.skipIf(!onWindows)("package caches", () => {
  const managers = {
    // `outside` is for Node's way of starting a program, `script` for the sandbox's shell.
    bun: { outside: [process.execPath, "install"], script: `"${process.execPath}" install`, cache: "BUN_INSTALL_CACHE_DIR" },
    pnpm: { outside: ["cmd.exe", "/c", "pnpm install"], script: "pnpm install", cache: "npm_config_store_dir" },
  }

  function project(folder: string) {
    writeFileSync(path.join(folder, "package.json"), JSON.stringify({ dependencies: { "is-number": "7.0.0" } }))
    return path.join(folder, "node_modules", "is-number", "index.js")
  }

  /** The files of the package as the cache keeps them, whatever names it gives them. */
  function cached(cache: string, original: string) {
    return (readdirSync(cache, { recursive: true }) as string[])
      .map((name) => path.join(cache, name))
      .filter((file) => statSync(file).isFile() && readFileSync(file, "utf8").startsWith(original))
  }

  for (const [name, manager] of Object.entries(managers)) {
    test(
      `a file that ${name} linked before is changed in the shared cache too`,
      async () => {
        const { root, project: folder } = fixture()
        const installed = project(folder)
        const cache = path.join(root, "shared-cache")
        const install = Bun.spawnSync(manager.outside, {
          cwd: folder,
          env: { ...process.env, [manager.cache]: cache, pnpm_config_store_dir: cache },
        })
        expect(`${install.exitCode} ${install.stderr}`).toStartWith("0 ")
        const original = readFileSync(installed, "utf8")
        expect(statSync(installed).nlink).toBeGreaterThan(1)
        const before = cached(cache, original)
        expect(before.length).toBeGreaterThan(0)

        await sandboxed(folder, root, "cmd.exe", `echo //changed>> ${path.relative(folder, installed)}`)
        expect(before.some((file) => readFileSync(file, "utf8").includes("//changed"))).toBe(true)
      },
      TIMEOUT,
    )

    test(
      `${name} inside the sandbox installs from a cache of its own`,
      async () => {
        const { root, project: folder } = fixture()
        const installed = project(folder)
        const install = await sandboxed(folder, root, "cmd.exe", manager.script)
        expect(`${install.exitCode} ${install.stderr}`).toStartWith("0 ")
        expect(cached(path.join(root, "temporary", "packages", name), readFileSync(installed, "utf8")).length).toBeGreaterThan(0)
      },
      TIMEOUT,
    )
  }
})

// Every test here says at which step and with which Windows error it failed: the launcher writes both to standard error.
describe.skipIf(!onWindows)("the AppContainer choice on Windows", () => {
  async function contained(network: "allow" | "deny", script: string, root: string, project: string) {
    const profile = shellProfile({
      project: [project],
      writable: [],
      protected: [],
      temporary: path.join(root, "temporary"),
      home: os.homedir(),
      network,
      windows: "appcontainer",
    })
    const launch = await Effect.runPromise(
      Effect.scoped(
        confineWith(windows(), profile, { command: script, args: [], cwd: project, shell: "cmd.exe", environment: process.env }),
      ),
    )
    // Not spawnSync: a server of this test has to answer while the command runs.
    const child = Bun.spawn([launch.command, ...launch.args], {
      cwd: launch.cwd,
      env: launch.environment,
      stdout: "pipe",
      stderr: "pipe",
      timeout: 120_000,
      killSignal: 9,
    })
    const [exitCode, stdout, stderr] = await Promise.all([
      child.exited,
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
    ])
    const said = `exit code ${exitCode}\nstderr: ${stderr}\nstdout: ${stdout}`
    // 125 is a command that never started; a test that expects a blocked command must not pass on that.
    expect(exitCode, said).not.toBe(125)
    return { exitCode, stdout, said }
  }

  function containerEntries(folder: string) {
    const result = Bun.spawnSync(["icacls", folder], { timeout: 30_000 })
    expect(result.exitCode, result.stderr.toString()).toBe(0)
    // icacls shows an AppContainer by its SID or, while its profile exists, by its name.
    return result.stdout.toString().match(/S-1-15-2-(?!1\b|2\b)[\d-]+|yukioshi[^:\r\n]*:/gi) ?? []
  }

  test(
    "writes in the project and cannot read a file beside it",
    async () => {
      const { root, project, outside } = fixture()
      writeFileSync(path.join(outside, "key"), "private-key-text")
      const made = await contained("allow", "echo x> made.txt", root, project)
      expect(made.exitCode, made.said).toBe(0)
      expect(existsSync(path.join(project, "made.txt")), made.said).toBe(true)
      const read = await contained("allow", `type "${path.join(outside, "key")}"`, root, project)
      expect(read.exitCode, read.said).not.toBe(0)
      expect(read.stdout).not.toContain("private-key-text")
    },
    TIMEOUT,
  )

  test(
    "takes its access list entries back",
    async () => {
      const { root, project } = fixture()
      const made = await contained("allow", "echo x> made.txt", root, project)
      expect(made.exitCode, made.said).toBe(0)
      for (const folder of [project, root, path.join(project, "made.txt")]) expect(containerEntries(folder)).toEqual([])
    },
    TIMEOUT,
  )

  test(
    "deny leaves no network",
    async () => {
      const { root, project } = fixture()
      const result = await contained("deny", "curl.exe -sS -m 20 https://example.com", root, project)
      expect(result.exitCode, result.said).not.toBe(0)
    },
    TIMEOUT,
  )

  for (const network of ["deny", "allow"] as const)
    test(
      `${network} does not reach a server on this computer`,
      async () => {
        const { root, project } = fixture()
        const server = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response("local-answer") })
        try {
          const result = await contained(network, `curl.exe -sS -m 20 http://127.0.0.1:${server.port}/`, root, project)
          expect(result.stdout, result.said).not.toContain("local-answer")
        } finally {
          await server.stop(true)
        }
      },
      TIMEOUT,
    )
})
