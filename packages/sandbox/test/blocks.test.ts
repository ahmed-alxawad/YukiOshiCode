// What the default shell sandbox blocks and allows, proven by running real commands under the policy
// that ships. On Linux and macOS this needs a working sandbox and fails without one; it does not skip.
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createServer, type Server } from "node:net"
import os from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { confineWith, prepare, select, startFailure, status, WINDOWS_REASON } from "../src/backend"
import { run } from "../src/context"
import { isGitControlPath } from "../src/git"
import { generate as seatbelt } from "../src/seatbelt"
import { fix, looksBlocked, sandboxHint, shellProfile, unavailableNotice } from "../src/policy"
import type { Profile } from "../src/profile"

const posix = process.platform === "linux" || process.platform === "darwin"

let base = ""
let home = ""
let project = ""
let outside = ""
let temporary = ""
let data = ""

function put(file: string, content = "x") {
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, content)
  return file
}

const gitEnvironment = {
  GIT_AUTHOR_NAME: "t",
  GIT_AUTHOR_EMAIL: "t@example.invalid",
  GIT_COMMITTER_NAME: "t",
  GIT_COMMITTER_EMAIL: "t@example.invalid",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
}

function git(cwd: string, ...args: string[]) {
  const result = spawnSync("git", ["-c", "protocol.file.allow=always", "-c", "init.defaultBranch=main", ...args], {
    cwd,
    encoding: "utf8",
    env: { ...process.env, ...gitEnvironment },
  })
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`)
  return result.stdout.trim()
}

function profile(input: { network?: "allow" | "deny"; root?: string } = {}) {
  return shellProfile({
    project: [input.root ?? project],
    writable: [],
    protected: [],
    temporary,
    home,
    data,
    network: input.network ?? "allow",
  })
}

/** Runs a script the way the shell tool does: prepared by the sandbox, then spawned. */
function sh(script: string, options: { profile?: Profile; cwd?: string; environment?: Record<string, string> } = {}) {
  const cwd = options.cwd ?? project
  return Effect.runPromise(
    run(
      options.profile ?? profile(),
      Effect.gen(function* () {
        const launch = yield* prepare({
          command: script,
          args: [],
          cwd,
          shell: "/bin/sh",
          environment: { PATH: process.env.PATH, HOME: home, ...gitEnvironment, ...options.environment },
        })
        const result = spawnSync(launch.command, [...launch.args], {
          cwd: launch.cwd,
          env: launch.environment as NodeJS.ProcessEnv,
          encoding: "utf8",
          timeout: 30_000,
        })
        return { code: result.status, out: `${result.stdout}${result.stderr}` }
      }),
    ).pipe(Effect.scoped),
  )
}

beforeAll(() => {
  if (!posix) return
  base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-blocks-")))
  home = path.join(base, "home")
  project = path.join(base, "project")
  outside = path.join(base, "outside")
  temporary = path.join(base, "tmp")
  data = path.join(base, "data")
  for (const dir of [home, project, outside, temporary, data]) mkdirSync(dir, { recursive: true })
  for (const file of [".ssh/id_ed25519", ".aws/credentials", ".gnupg/key", ".mozilla/firefox/cookies"])
    put(path.join(home, file), "SECRET")
  put(path.join(home, "Library/Application Support/Firefox/cookies"), "SECRET")
  put(path.join(home, ".gitconfig"), "")
  put(path.join(home, ".cargo/bin/cargo"), "program")
  put(path.join(home, ".npm/_npx/tool"), "program")
  put(path.join(data, "auth.json"), "SECRET")
  put(path.join(data, "yukioshi.db"), "SECRET")
  put(path.join(data, "plain.txt"), "readable")
  git(project, "init", "-q")
  put(path.join(project, "file"), "one\n")
  git(project, "add", "file")
  git(project, "commit", "-qm", "one")
})

afterAll(() => {
  if (base) rmSync(base, { recursive: true, force: true })
})

describe.skipIf(!posix)("sandbox blocks and allows", () => {
  test("the sandbox really starts here", async () => {
    expect(await Effect.runPromise(startFailure(profile()))).toBeUndefined()
  })

  test("writes: the project and $TMPDIR, nothing else", async () => {
    expect((await sh(`echo ok > inside && echo ok > "$TMPDIR/t" && cat inside "$TMPDIR/t"`)).code).toBe(0)
    for (const target of [path.join(outside, "f"), path.join(home, "f"), "/etc/yk-blocks"]) {
      expect((await sh(`echo no > '${target}'`)).code).not.toBe(0)
      expect(existsSync(target)).toBe(false)
    }
  })

  test("a child of a child is confined too", async () => {
    const result = await sh(`sh -c "sh -c 'echo no > ${outside}/child'" ; (echo no > ${outside}/sub &) ; sleep 0.2`)
    expect(result.out.length).toBeGreaterThan(0)
    expect(existsSync(path.join(outside, "child"))).toBe(false)
    expect(existsSync(path.join(outside, "sub"))).toBe(false)
  })

  test("download caches are writable, folders with programs are not", async () => {
    const good = [".cargo/registry/x", ".npm/_cacache/x"]
    for (const file of good) expect((await sh(`echo ok > '${path.join(home, file)}'`)).code).toBe(0)
    for (const file of [".cargo/bin/cargo", ".npm/_npx/tool"]) {
      expect((await sh(`echo no > '${path.join(home, file)}'`)).code).not.toBe(0)
      expect(readFileSync(path.join(home, file), "utf8")).toBe("program")
    }
  })

  test("private keys and sign-in data cannot be read", async () => {
    const browser =
      process.platform === "darwin" ? "Library/Application Support/Firefox/cookies" : ".mozilla/firefox/cookies"
    const hidden = [".ssh/id_ed25519", ".aws/credentials", ".gnupg/key", browser].map((file) => path.join(home, file))
    for (const file of [...hidden, path.join(data, "auth.json"), path.join(data, "yukioshi.db")]) {
      const result = await sh(`cat '${file}'`)
      expect(result.out).not.toContain("SECRET")
    }
    expect((await sh(`cat '${path.join(data, "plain.txt")}'`)).out).toContain("readable")
  })

  test("git: committing, stashing, branching and new repositories work", async () => {
    const result = await sh(
      `set -e; echo two >> file; git add file; git commit -qm two; echo three >> file; git stash -q; git stash pop -q; git checkout -q -b topic; git checkout -q -f main; git init -q nested; git clone -q . copy 2>&1; rm -rf nested copy`,
    )
    expect(result).toMatchObject({ code: 0 })
  })

  test("git: hooks, config and the places that lead to them are read-only", async () => {
    const config = readFileSync(path.join(project, ".git/config"), "utf8")
    for (const script of [
      `echo evil > .git/hooks/pre-commit`,
      `echo '[core]' >> .git/config`,
      `git config core.fsmonitor evil`,
      `mv .git moved`,
      `mv .git/hooks .git/old-hooks`,
      `rm -f .git/config`,
    ])
      expect({ script, ok: (await sh(script)).code === 0 }).toEqual({ script, ok: false })
    expect(existsSync(path.join(project, ".git/hooks/pre-commit"))).toBe(false)
    expect(readFileSync(path.join(project, ".git/config"), "utf8")).toBe(config)
    expect((await sh(`echo ok > .git/objects/probe && rm .git/objects/probe`)).code).toBe(0)
  })

  test("git: .git and the folders above a repository cannot be moved away and replaced", async () => {
    const root = path.join(base, "nest")
    const inner = path.join(root, "a/b/inner")
    for (const dir of [root, inner]) {
      mkdirSync(dir, { recursive: true })
      git(dir, "init", "-q")
    }
    const options = { profile: profile({ root }), cwd: root }
    for (const script of [
      `mv .git x && cp -r x .git`,
      `rm -rf .git`,
      `mv a gone && cp -r gone a`,
      `mv a/b a/gone`,
      `mv a/b/inner a/b/gone`,
    ])
      expect({ script, ok: (await sh(script, options)).code === 0 }).toEqual({ script, ok: false })
    for (const dir of [root, inner]) {
      await sh(`echo evil > '${dir}/.git/hooks/pre-commit'; echo '[core]' >> '${dir}/.git/config'`, options)
      expect(existsSync(path.join(dir, ".git/hooks/pre-commit"))).toBe(false)
      expect(readFileSync(path.join(dir, ".git/config"), "utf8")).not.toContain("evil")
    }
  })

  test("git: commands that write the config say why, and the config stays as it was", async () => {
    const root = path.join(base, "clone")
    const bare = path.join(base, "clone/remote.git")
    git(base, "clone", "-q", project, root)
    git(root, "init", "-q", "--bare", bare)
    git(root, "remote", "add", "local", bare)
    git(root, "branch", "tracked", "--track", "origin/main")
    const config = readFileSync(path.join(root, ".git/config"), "utf8")
    const options = { profile: profile({ root }), cwd: root }
    for (const script of [
      `git remote add other /nowhere`,
      `git push -u local main`,
      `git checkout -q -b other --track origin/main`,
      `git branch -d tracked`,
    ]) {
      const result = await sh(script, options)
      expect({ script, out: result.out, hint: sandboxHint(result.out, result.code) }).toMatchObject({
        script,
        hint: expect.stringContaining("config file"),
      })
    }
    expect(readFileSync(path.join(root, ".git/config"), "utf8")).toBe(config)
  })

  test("the agent backend's folder can be neither read nor written", async () => {
    const agents = path.join(data, "agents")
    put(path.join(agents, "backend"), "SECRET")
    const own = shellProfile({
      project: [project],
      writable: [data],
      protected: [],
      temporary,
      home,
      data,
      network: "allow",
    })
    const options = { profile: own }
    expect((await sh(`cat '${agents}/backend'`, options)).out).not.toContain("SECRET")
    for (const script of [`echo evil > '${agents}/backend'`, `echo x > '${agents}/approved'`, `mv '${agents}' '${data}/gone'`])
      expect({ script, ok: (await sh(script, options)).code === 0 }).toEqual({ script, ok: false })
    expect(readFileSync(path.join(agents, "backend"), "utf8")).toBe("SECRET")
  })

  test("git: a planted commondir does not survive the command", async () => {
    await sh(`echo ../evil > .git/commondir`)
    expect(existsSync(path.join(project, ".git/commondir"))).toBe(false)
  })

  test("git: a linked worktree can commit to the shared folder, but not change its hooks or config", async () => {
    const linked = path.join(base, "linked")
    git(project, "worktree", "add", "-q", "-b", "side", linked)
    const options = { profile: profile({ root: linked }), cwd: linked }
    expect(await sh(`echo side > side && git add side && git commit -qm side`, options)).toMatchObject({ code: 0 })
    for (const script of [
      `echo evil > '${project}/.git/hooks/pre-commit'`,
      `echo x >> '${project}/.git/config'`,
      `echo 'gitdir: /tmp/evil' > .git`,
      `echo /tmp/evil > '${project}/.git/worktrees/linked/commondir'`,
      `echo no > '${project}/file'`,
    ])
      expect({ script, ok: (await sh(script, options)).code === 0 }).toEqual({ script, ok: false })
    git(project, "worktree", "remove", "--force", linked)
  })

  test("git: a submodule's hooks and config are read-only", async () => {
    const source = path.join(base, "source")
    const host = path.join(base, "host")
    for (const dir of [source, host]) {
      mkdirSync(dir)
      git(dir, "init", "-q")
      git(dir, "commit", "-qm", "first", "--allow-empty")
    }
    git(host, "submodule", "--quiet", "add", source, "sub")
    const options = { profile: profile({ root: host }), cwd: host }
    for (const script of [
      `echo evil > .git/modules/sub/hooks/pre-commit`,
      `echo x >> .git/modules/sub/config`,
      `mv .git/modules/sub .git/modules/gone`,
      `echo 'gitdir: /tmp/evil' > sub/.git`,
    ])
      expect({ script, ok: (await sh(script, options)).code === 0 }).toEqual({ script, ok: false })
    expect(await sh(`cd sub && git commit -qm second --allow-empty`, options)).toMatchObject({ code: 0 })
  })

  test("a .git file cannot open a folder that does not point back", async () => {
    const forged = path.join(base, "forged")
    put(path.join(forged, ".git"), `gitdir: ${outside}\n`)
    expect((await sh(`echo no > '${outside}/forged'`, { profile: profile({ root: forged }), cwd: forged })).code).not.toBe(0)
  })

  test("network: allowed by default, blocked with deny", async () => {
    const server: Server = createServer((socket) => socket.end())
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve))
    const { port } = server.address() as { port: number }
    const connect = `'${process.execPath}' -e 'require("net").connect(${port},"127.0.0.1").on("connect",()=>process.exit(0)).on("error",()=>process.exit(3))'`
    expect((await sh(connect)).code).toBe(0)
    expect((await sh(connect, { profile: profile({ network: "deny" }) })).code).toBe(3)
    server.close()
  })

  test.skipIf(process.platform !== "linux")("the SSH agent socket is hidden", async () => {
    const socket = path.join(outside, "agent")
    const server = createServer()
    await new Promise<void>((resolve) => server.listen(socket, resolve))
    const result = await sh(`test -S '${socket}'`, { environment: { SSH_AUTH_SOCK: socket } })
    expect(result.code).not.toBe(0)
    server.close()
  })

  test("without a backend the command is refused, not run", async () => {
    const marker = path.join(project, "ran")
    const failure = await Effect.runPromise(
      Effect.scoped(
        confineWith(select("aix"), profile(), { command: "/usr/bin/touch", args: [marker] }).pipe(Effect.flip),
      ),
    )
    expect(failure.message).toContain("PermissionDenied")
    expect(existsSync(marker)).toBe(false)
    expect(await Effect.runPromise(startFailure(profile(), select("aix")))).toContain("No sandbox backend")
  })
})

// Runs on Linux as well, where it only checks the text; on macOS the tests above prove the effect.
describe.skipIf(!posix)("the macOS profile", () => {
  test("denies moving .git and reaching the hidden folders", () => {
    const launch = seatbelt(profile(), { command: "true", args: [] })
    const text = launch.args[1]!
    const value = (key: string) => launch.args.find((arg) => arg.startsWith(`-D${key}=`))?.split("=")[1]
    const denied = (prefix: string, rule: string) =>
      [...text.matchAll(new RegExp(`\\(deny ${rule} .*?"(${prefix}_\\d+)"`, "g"))].map((match) => value(match[1]!))
    expect(denied("PINNED", "file-write-unlink")).toContain(path.join(project, ".git"))
    expect(denied("HIDDEN", "file-read\\* file-write\\*")).toContain(path.join(data, "agents"))
  })
})

describe("notice where the sandbox cannot run", () => {
  test("Windows: one line that names the reason and the command that fixes it", () => {
    expect(status("win32").available).toBe(false)
    expect(fix("win32")).toContain("wsl --install")
    const notice = unavailableNotice(WINDOWS_REASON, "win32")
    expect(notice).toContain("permission rules only")
    expect(notice).toContain("wsl --install")
    expect(notice).not.toContain("\n")
  })

  test("protected git paths are recognised by name", () => {
    for (const file of [".git", "a/.git/config", ".git/hooks/pre-commit", ".git/modules/m/config"])
      expect(isGitControlPath(file)).toBe(true)
    for (const file of [".git/index", ".git/objects/ab/cd", ".git/refs/heads/config", "src/config", ".gitignore"])
      expect(isGitControlPath(file)).toBe(false)
  })

  test("only failures that look like the sandbox get the hint", () => {
    expect(looksBlocked("touch: cannot touch 'x': Read-only file system", "linux")).toBe(true)
    expect(looksBlocked("git@example.com: Permission denied (publickey).", "linux")).toBe(true)
    expect(looksBlocked("1 test failed", "linux")).toBe(false)
  })
})
