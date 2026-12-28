import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawn, spawnSync } from "node:child_process"
import { createServer } from "node:net"
import { existsSync, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { backendSupport } from "../src/backend"
import { generate } from "../src/bubblewrap"
import { generate as seatbelt } from "../src/seatbelt"
import { shellProfile, type PolicyInput } from "../src/policy"

// The local server keeps its password in the registration and settings files of the state and config
// folders. It listens on loopback, so a command that reads the password and reaches it runs as the user
// outside the sandbox. A fake server stands in for it here. Files are not hidden by name: a file created
// or renamed in place while a command runs is hidden too, because the whole folder is.
const available = process.platform === "linux" && backendSupport({ mode: "deny", allowedHosts: [] }).available
const PASSWORD = "fake-server-password"

let base = ""
let work = ""
let state = ""
let login = ""
let server: ReturnType<typeof Bun.serve> | undefined
let counter = 0

function input(extra: Partial<PolicyInput> = {}): PolicyInput {
  return {
    project: [work],
    writable: [],
    protected: [],
    temporary: path.join(base, "tmp"),
    home: path.join(base, "home"),
    data: path.join(base, "data"),
    network: "allow",
    platform: "linux",
    ...extra,
  }
}

// Code for the sandbox: asks the fake server for its status. With `ready` and `go`, it announces itself
// and waits until the host has changed the files, then reads them.
function probe(options: { file?: string; password?: string; ready?: string; go?: string }) {
  const url = `http://127.0.0.1:${server?.port}/`
  const wait =
    options.ready && options.go
      ? `fs.writeFileSync(${JSON.stringify(options.ready)}, ""); while (!fs.existsSync(${JSON.stringify(options.go)})) await new Promise((done) => setTimeout(done, 20));`
      : ""
  const find =
    options.password !== undefined
      ? `const password = ${JSON.stringify(options.password)};`
      : `let password = ""; try { password = JSON.parse(fs.readFileSync(${JSON.stringify(options.file)}, "utf8")).password } catch {}`
  return `(async () => { const fs = require("fs"); ${wait} ${find} console.log(await fetch(${JSON.stringify(url)}, { headers: { authorization: "Basic " + btoa("yukioshi:" + password) } }).then((response) => response.status, () => "unreachable")); })();`
}

// Starts a sandboxed program; resolves with its output when it ends.
function launch(profile: ReturnType<typeof shellProfile>, code: string) {
  const command = generate(
    profile,
    { command: process.execPath, args: ["-e", code], cwd: work, environment: { PATH: process.env.PATH } },
    "/usr/bin/bwrap",
  )
  return new Promise<string>((resolve, reject) => {
    const child = spawn(command.command, [...command.args], { env: command.environment as NodeJS.ProcessEnv })
    let stdout = ""
    child.stdout.on("data", (chunk) => (stdout += chunk))
    const timer = setTimeout(() => child.kill("SIGKILL"), 20_000)
    child.on("error", reject)
    child.on("close", () => {
      clearTimeout(timer)
      resolve(stdout.trim())
    })
  })
}

async function waitFor(condition: () => boolean) {
  const started = Date.now()
  while (!condition()) {
    if (Date.now() - started > 10_000) throw new Error("timed out waiting for the sandboxed command")
    await new Promise((done) => setTimeout(done, 20))
  }
}

// Starts the command, waits until it is running, changes the files with `change`, then lets it read them.
async function runWhile(profile: ReturnType<typeof shellProfile>, options: { file: string }, change: () => void) {
  counter += 1
  const ready = path.join(work, `ready-${counter}`)
  const go = path.join(work, `go-${counter}`)
  const done = launch(profile, probe({ ...options, ready, go }))
  await waitFor(() => existsSync(ready))
  change()
  writeFileSync(go, "")
  return done
}

beforeAll(() => {
  base = realpathSync(mkdtempSync(path.join(os.tmpdir(), "yk-server-login-")))
  work = path.join(base, "work")
  state = path.join(base, "state")
  for (const dir of [work, state, path.join(base, "tmp"), path.join(base, "home"), path.join(base, "data")]) mkdirSync(dir)
  server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch: (request) =>
      request.headers.get("authorization") === `Basic ${btoa(`yukioshi:${PASSWORD}`)}`
        ? new Response("ok")
        : new Response("denied", { status: 401 }),
  })
  login = path.join(state, "service.json")
  writeFileSync(login, JSON.stringify({ url: `http://127.0.0.1:${server.port}`, password: PASSWORD }))
})

afterAll(() => {
  server?.stop(true)
  rmSync(base, { recursive: true, force: true })
})

describe.skipIf(!available)("the local server's login is hidden from sandboxed commands", () => {
  test("a command with the network open cannot read the login file and sign in", async () => {
    const result = await launch(shellProfile(input({ server: [state] })), probe({ file: login }))
    expect(result).toBe("401")
  })

  test("the same command reaches the server when it knows the password, so the probe is meaningful", async () => {
    const result = await launch(shellProfile(input({ server: [state] })), probe({ password: PASSWORD }))
    expect(result).toBe("200")
  })

  test("the folder is hidden as a whole, not only the login file", async () => {
    const code = `console.log(require("fs").readdirSync(${JSON.stringify(state)}).length)`
    expect(await launch(shellProfile(input({ server: [state] })), code)).toBe("0")
  })

  test("a login file renamed over the old one while a command runs is not visible", async () => {
    const next = path.join(base, "service.next")
    const result = await runWhile(shellProfile(input({ server: [state] })), { file: login }, () => {
      writeFileSync(next, JSON.stringify({ url: `http://127.0.0.1:${server?.port}`, password: PASSWORD }))
      renameSync(next, login)
    })
    expect(result).toBe("401")
  })

  test("a login file created in a folder that was empty while a command runs is not visible", async () => {
    const fresh = path.join(base, "fresh")
    const file = path.join(fresh, "service.json")
    const result = await runWhile(shellProfile(input({ server: [fresh] })), { file }, () => {
      writeFileSync(file, JSON.stringify({ password: PASSWORD }))
    })
    expect(result).toBe("401")
  })

  test("the backend folder is hidden with the other folders, so its socket cannot be connected", async () => {
    const agents = path.join(base, "data", "agents")
    mkdirSync(agents, { recursive: true })
    const listener = createServer()
    await new Promise<void>((resolve) => listener.listen(path.join(agents, "agentd.sock"), resolve))
    const code = `require("net").connect({ path: ${JSON.stringify(path.join(agents, "agentd.sock"))} }).on("connect", () => process.exit(0)).on("error", () => process.exit(3))`
    const result = spawnSync(
      generate(shellProfile(input()), { command: process.execPath, args: ["-e", code], cwd: work }, "/usr/bin/bwrap").command,
      [],
      { encoding: "utf8" },
    )
    listener.close()
    expect(result.status).not.toBe(0)
  })

  test("a writable folder inside a server folder refuses the command instead of hiding it", () => {
    const inner = path.join(state, "inner")
    mkdirSync(inner, { recursive: true })
    const profile = shellProfile(input({ server: [state], writable: [inner] }))
    expect(() => generate(profile, { command: "/bin/true", args: [], cwd: work }, "/usr/bin/bwrap")).toThrow(/hidden folder/)
  })

  test("the sandboxed command keeps working: it runs and writes in the project", () => {
    const launched = generate(shellProfile(input({ server: [state] })), { command: "/bin/sh", args: ["-c", `echo ok > ${work}/out && cat ${work}/out`], cwd: work }, "/usr/bin/bwrap")
    expect(spawnSync(launched.command, [...launched.args], { encoding: "utf8", timeout: 20_000 }).stdout.trim()).toBe("ok")
  })
})

// The path as it stands inside a Seatbelt regular expression.
const regex = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")

describe("seatbelt profile of the local server", () => {
  test("a writable folder inside a server folder refuses the command on macOS too", () => {
    const inner = path.join(state, "inner")
    mkdirSync(inner, { recursive: true })
    const profile = shellProfile(input({ server: [state], writable: [inner], platform: "darwin" }))
    expect(() => seatbelt(profile, { command: "/bin/true", args: [], cwd: work })).toThrow(/hidden folder/)
  })

  test("the server folder is denied reads, writes and unix sockets by its path, so later files are covered", () => {
    const profile = shellProfile(input({ server: [state], platform: "darwin" }))
    const launch = seatbelt(profile, { command: "/bin/true", args: [], cwd: work })
    const text = String(launch.args[1])
    const key = `HIDDEN_${profile.filesystem.denyRead?.indexOf(state)}`
    expect(launch.args).toContain(`-D${key}=${state}`)
    expect(text).toContain(`(deny file-read* file-write* (require-any (literal (param "${key}")) (subpath (param "${key}"))))`)
    expect(text).toContain(`(deny network-outbound (remote unix-socket (path-regex #"^${regex(state)}(/|$)")))`)
  })
})
