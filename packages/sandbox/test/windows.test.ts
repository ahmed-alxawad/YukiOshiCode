import { afterAll, describe, expect, test } from "bun:test"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect, Result } from "effect"
import { confineWith, status } from "../src/backend"
import { normalize } from "../src/path"
import { sandboxHint, shellProfile } from "../src/policy"
import type { Profile } from "../src/profile"
import { windows } from "../src/windows"

// These run everywhere: a shell script stands in for the helper program. What the real one does
// on Windows is tested in windows-real.test.ts.
const posix = process.platform === "win32" ? test.skip : test

const root = mkdtempSync(path.join(os.tmpdir(), "sandbox-windows-"))
afterAll(() => rmSync(root, { recursive: true, force: true }))

let next = 0
function fake(script = 'echo held; cat > /dev/null') {
  const folder = path.join(root, String(next++))
  const project = path.join(folder, "project")
  mkdirSync(project, { recursive: true })
  const helper = path.join(folder, "helper")
  const log = path.join(folder, "started")
  writeFileSync(helper, `#!/bin/sh\necho "$@" >> '${log}'\n${script}\n`)
  chmodSync(helper, 0o755)
  const backend = windows({ helper: () => helper, settings: () => path.join(folder, "settings") })
  const starts = () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : [])
  return { folder, project, helper, backend, starts }
}

function profile(writable: string[], change: Partial<Profile["filesystem"]> = {}, mode: "allow" | "deny" = "allow"): Profile {
  return {
    filesystem: {
      allowWrite: writable.map((item) => ({ path: item, kind: "subtree" as const })),
      denyWrite: [],
      denyNames: [],
      ...change,
    },
    network: { mode, allowedHosts: [] },
    environment: { deny: [], set: {} },
  }
}

function run(backend: ReturnType<typeof windows>, input: Profile, launch: Parameters<typeof confineWith>[2]) {
  return Effect.runPromise(Effect.result(Effect.scoped(confineWith(backend, input, launch))))
}

async function prepared(...args: Parameters<typeof run>) {
  const result = await run(...args)
  if (Result.isFailure(result)) throw result.failure
  return result.success
}

async function refused(...args: Parameters<typeof run>) {
  const result = await run(...args)
  if (!Result.isFailure(result)) throw new Error("the command was not refused")
  return result.failure.message
}

describe("Windows launcher", () => {
  posix("holds the folders once a session and keeps the paths it started with", async () => {
    const { project, folder, backend, helper, starts } = fake()
    const later = path.join(folder, "later")
    const input = profile([project, later])
    const first = await prepared(backend, input, { command: "git", args: ["status"], environment: {} })
    mkdirSync(later)
    const second = await prepared(backend, input, { command: "git", args: ["status"], environment: {} })

    expect(first.command).toBe(helper)
    expect(first.args[0]).toBe("--settings")
    expect(first.args.slice(2)).toEqual(["--", "git", "status"])
    expect(second.args).toEqual(first.args)
    expect(starts()).toEqual([`--settings ${first.args[1]} --hold`])
    expect(JSON.parse(readFileSync(first.args[1]!, "utf8"))).toEqual({ writable: [project], hidden: [], network: "allow" })
    expect(path.relative(project, first.args[1]!).startsWith("..")).toBe(true)
  })

  // `Sandbox.run` resolves a profile before each command. A command controls what is in its
  // writable folders, so a resolved path could be wherever its link points.
  posix("keeps the path as given when the folder is swapped for a link between commands", async () => {
    const { folder, project, backend, starts } = fake()
    const extra = path.join(folder, "extra")
    mkdirSync(extra)
    const launch = { command: "a", args: [], environment: {} }
    const command = () =>
      Effect.runPromise(
        Effect.scoped(
          Effect.flatMap(normalize(profile([project, extra])), (input) => backend.prepare(input, launch)),
        ),
      )
    const first = await command()
    rmSync(extra, { recursive: true })
    symlinkSync(folder, extra)
    const second = await command()

    expect(second.args).toEqual(first.args)
    expect(starts()).toHaveLength(1)
    expect(JSON.parse(readFileSync(first.args[1]!, "utf8")).writable).toEqual([project, extra])
  })

  posix("passes a script to the shell the way that shell reads it", async () => {
    const { project, backend } = fake()
    const argv = async (shell: string) =>
      (await prepared(backend, profile([project]), { command: "echo a b", args: [], shell, environment: {} })).args.slice(3)
    expect(await argv("C:\\Windows\\System32\\cmd.exe")).toEqual(["C:\\Windows\\System32\\cmd.exe", "/c", "echo a b"])
    expect(await argv("C:\\pwsh\\pwsh.exe")).toEqual(["C:\\pwsh\\pwsh.exe", "-NoProfile", "-NonInteractive", "-Command", "echo a b"])
    expect(await argv("C:\\Git\\bin\\bash.exe")).toEqual(["C:\\Git\\bin\\bash.exe", "-c", "echo a b"])
  })

  posix("starts a new hold when the last one has died", async () => {
    const { project, backend, starts } = fake("echo held")
    await prepared(backend, profile([project]), { command: "a", args: [], environment: {} })
    await Bun.sleep(200)
    await prepared(backend, profile([project]), { command: "a", args: [], environment: {} })
    expect(starts()).toHaveLength(2)
  })

  posix("the hold neither keeps this program running nor outlives it", async () => {
    const { project, folder, helper } = fake("echo held; cat > /dev/null; echo done > \"$(dirname \"$0\")/released\"")
    const script = path.join(folder, "session.ts")
    const source = (file: string) => JSON.stringify(path.resolve(import.meta.dir, "../src", file))
    writeFileSync(
      script,
      `import { confineWith } from ${source("backend.ts")}
import { windows } from ${source("windows.ts")}
import { Effect } from ${JSON.stringify(Bun.resolveSync("effect", import.meta.dir))}
const backend = windows({ helper: () => ${JSON.stringify(helper)}, settings: () => ${JSON.stringify(path.join(folder, "settings"))} })
const profile = ${JSON.stringify(profile([project]))}
await Effect.runPromise(Effect.scoped(confineWith(backend, profile, { command: "a", args: [], environment: {} })))
`,
    )
    const session = Bun.spawn([process.execPath, script], { stdout: "ignore", stderr: "inherit", timeout: 20_000 })
    expect(await session.exited).toBe(0)
    const released = path.join(folder, "released")
    for (let tries = 0; !existsSync(released) && tries < 100; tries++) await Bun.sleep(50)
    expect(existsSync(released)).toBe(true)
  })

  posix("refuses the command with what the helper said when the folders cannot be held", async () => {
    const { project, backend } = fake("echo 'not run: you must own the folder' >&2; exit 125")
    const message = await refused(backend, profile([project]), { command: "a", args: [], environment: {} })
    expect(message).toContain("you must own the folder")
  })

  test("refuses a blocked network and hidden folders instead of running with less", async () => {
    const { project, backend, starts } = fake()
    const launch = { command: "a", args: [], environment: {} }
    expect(await refused(backend, profile([project], {}, "deny"), launch)).toContain('"network": "deny"')
    expect(await refused(backend, profile([project], { denyRead: ["/secret"] }), launch)).toContain("cannot hide")
    const kept = profile([project], { denyWrite: [{ path: path.join(project, "keep"), kind: "subtree" }] })
    expect(await refused(backend, kept, launch)).toContain("cannot keep")
    expect(starts()).toEqual([])
  })

  test("a missing helper is named, with what to do about it", async () => {
    const missing = windows({ helper: () => path.join(root, "nothing.exe") })
    expect(missing.support()).toMatchObject({ available: false })
    expect(missing.support().reason).toContain("nothing.exe is missing")
    expect(missing.support().reason).toContain("reinstall")
    expect(status("win32", missing)).toMatchObject({ available: false })
  })

  test("status says which parts of the sandbox are missing on Windows", () => {
    const result = status("win32", fake().backend)
    expect(result.available).toBe(true)
    expect(result.summary).toContain("limits writing only")
    expect(result.summary).toContain("private keys and sign-in data are not hidden")
    expect(result.summary).toContain("network is not blocked")
    expect(result.summary).toContain("git hooks and config are not protected")
  })

  test("the Windows profile hides nothing and keeps package installs out of the shared caches", () => {
    const temporary = path.join(root, "temporary")
    const result = shellProfile({
      platform: "win32",
      project: ["/project"],
      writable: [],
      protected: [],
      temporary,
      home: root,
      network: "allow",
    })
    expect(result.filesystem.denyRead).toEqual([])
    expect(result.filesystem.optionalWrite).toEqual([])
    expect(result.filesystem.allowWrite.map((rule) => rule.path)).toEqual(["/project", temporary])
    for (const name of ["BUN_INSTALL_CACHE_DIR", "npm_config_cache", "npm_config_store_dir", "pnpm_config_store_dir"])
      expect(result.environment.set[name]!.startsWith(temporary)).toBe(true)
  })

  test("a refused write on Windows gets a hint that does not promise hidden keys", () => {
    const hint = sandboxHint("Access is denied.", 1, "win32")
    expect(hint).toContain("sandbox")
    expect(hint).not.toContain("hidden")
  })
})

// Never the weaker sandbox instead: what the AppContainer cannot do is refused.
describe("the AppContainer choice", () => {
  posix("refuses the command instead of running it at low integrity", async () => {
    const { project, folder, helper } = fake()
    // These are not Windows paths, so no plan can be made of them.
    const backend = windows({ helper: () => helper, settings: () => folder, state: () => path.join(folder, "state"), home: () => folder })
    const input = { ...profile([project]), windows: "appcontainer" as const }
    expect(await refused(backend, input, { command: "exit 0", args: [], cwd: project, shell: "cmd.exe" })).toContain("AppContainer")
  })

  test("is tried on the temporary folder only, and the default is tried as it is", () => {
    const backend = windows()
    const input = profile(["C:\\project"], { temporaryDirectory: "C:\\temp" })
    expect(backend.probeProfile!(input)).toBe(input)
    const probe = backend.probeProfile!({ ...input, windows: "appcontainer" })
    expect(probe.filesystem.allowWrite.map((rule) => rule.path)).toEqual(["C:\\temp"])
    expect(probe.windows).toBe("appcontainer")
  })

  test("hides sign-in folders, which low integrity cannot", () => {
    const home = path.join(root, "home")
    mkdirSync(path.join(home, ".ssh"), { recursive: true })
    const made = (mode?: "appcontainer") =>
      shellProfile({
        project: [path.join(home, "app")],
        writable: [],
        protected: [],
        temporary: path.join(root, "temporary"),
        home,
        network: "deny",
        platform: "win32",
        windows: mode,
        env: {},
      })
    expect(made().filesystem.denyRead).toEqual([])
    expect(made().windows).toBeUndefined()
    expect(made("appcontainer").filesystem.denyRead).toContain(path.join(home, ".ssh"))
    expect(made("appcontainer").windows).toBe("appcontainer")
  })
})
