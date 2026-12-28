// A folder can be read-only as a whole while some folders inside it stay writable, so that names that do
// not exist yet are protected too, also when the folder lies inside the project.
import { afterAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { prepare } from "../src/backend"
import { assertWrite, run } from "../src/context"
import { generate as seatbelt } from "../src/seatbelt"
import type { Profile } from "../src/profile"

const root = realpathSync.native(mkdtempSync(path.join(os.tmpdir(), "yk-reopen-")))
const data = path.join(root, "data")
mkdirSync(path.join(data, "log"), { recursive: true })
afterAll(() => rmSync(root, { recursive: true, force: true }))

const subtree = (value: string) => ({ path: value, kind: "subtree" as const })
const profile: Profile = {
  filesystem: {
    allowWrite: [subtree(root), subtree(path.join(data, "log"))],
    denyWrite: [subtree(data)],
    reopen: [subtree(path.join(data, "log"))],
    denyNames: [],
  },
  network: { mode: "allow", allowedHosts: [] },
  environment: { deny: [], set: {} },
}

const sh = (script: string) =>
  Effect.runPromise(
    run(
      profile,
      Effect.gen(function* () {
        const launch = yield* prepare({ command: script, args: [], cwd: root, shell: "/bin/sh", environment: {} })
        return spawnSync(launch.command, [...launch.args], { cwd: root, encoding: "utf8" }).status
      }).pipe(Effect.scoped),
    ),
  )

const allowed = (file: string) =>
  Effect.runPromise(
    run(profile, assertWrite(file)).pipe(
      Effect.as(true),
      Effect.catch(() => Effect.succeed(false)),
    ),
  )

describe("reopened folders", () => {
  test.skipIf(process.platform === "win32")("commands cannot create names in the folder", async () => {
    expect(await sh("echo x > data/secrets")).not.toBe(0)
    expect(await sh("mkdir data/agents")).not.toBe(0)
    expect(await sh("echo x > data/log/run.log && echo x > beside")).toBe(0)
    expect(existsSync(path.join(data, "secrets"))).toBe(false)
  })

  test("the file tool check agrees", async () => {
    expect(await allowed(path.join(data, "new.json"))).toBe(false)
    expect(await allowed(path.join(data, "log", "run.log"))).toBe(true)
    expect(await allowed(path.join(root, "beside"))).toBe(true)
  })

  test("Seatbelt leaves the reopened folder out of the refusal", () => {
    const text = seatbelt(profile, { command: "true", args: [], cwd: root }).args[1]!
    expect(text).toContain(
      '(require-any (require-not (subpath (param "DENY_WRITE_0"))) (require-any (literal (param "REOPEN_0")) (subpath (param "REOPEN_0"))))',
    )
  })
})

// Binding a reopened folder again must not lift the pins on the git folders beneath it.
describe("reopened folders and git", () => {
  for (const [name, open] of [
    ["the repository itself", "open/repo"],
    ["a folder above the repository", "open"],
  ] as const) {
    test.skipIf(process.platform === "win32")(`${name}: .git cannot be replaced`, async () => {
      const base = path.join(root, `git-${open.replace("/", "-")}`)
      const repo = path.join(base, "open", "repo")
      mkdirSync(repo, { recursive: true })
      expect(spawnSync("git", ["init", "-q", repo]).status).toBe(0)
      const folder = path.join(base, open === "open" ? "open" : "open/repo")
      const withGit: Profile = {
        ...profile,
        filesystem: {
          allowWrite: [subtree(folder)],
          denyWrite: [],
          reopen: [subtree(folder)],
          denyNames: [],
          git: { roots: [repo], home: base },
        },
      }
      await Effect.runPromise(
        run(
          withGit,
          Effect.gen(function* () {
            const launch = yield* prepare({
              command: "echo ran > ran && mv .git moved && mkdir .git && echo x > .git/config",
              args: [],
              cwd: repo,
              shell: "/bin/sh",
              environment: {},
            })
            const result = spawnSync(launch.command, [...launch.args], { cwd: repo, encoding: "utf8" })
            // The command ran, and it was the rename that the sandbox refused.
            // bubblewrap answers with a busy mount point, Seatbelt with a refusal.
            expect(result.stderr).toContain(process.platform === "darwin" ? "Operation not permitted" : "busy")
          }).pipe(Effect.scoped),
        ),
      )
      expect(existsSync(path.join(repo, "moved"))).toBe(false)
      expect(existsSync(path.join(repo, ".git", "HEAD"))).toBe(true)
    })
  }
})
