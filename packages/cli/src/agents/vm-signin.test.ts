import { describe, expect, test } from "bun:test"
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs"
import path from "node:path"
import { homeVolumeName } from "./vm-signin-home"
import {
  chownArgs,
  checkVolumeJson,
  createVolumeArgs,
  engineEnv,
  labelsOf,
  LIST_VOLUMES_ARGS,
  login,
  removeSignin,
  removeVolumeArgs,
  signinRunArgs,
  signinStatus,
  volumeName,
  type EngineEnv,
  type SigninIo,
  type SigninOptions,
} from "./vm-signin"

// Only a fake engine: nothing here runs docker, podman or a shell. The uid is a test-only number, so the
// volume names are yukioshi-signin-4242-<agent> and no real user's volume name is ever built.
const UID = 4242
const GID = 4243
const CLAUDE = volumeName(UID, "claude")
const HOME_T1 = homeVolumeName("t1")
const ENV: EngineEnv = { PATH: "/usr/bin", HOME: "/home/test" }

interface Call {
  readonly kind: "capture" | "run"
  readonly program: string
  readonly args: readonly string[]
  readonly env: EngineEnv
}

interface Fake {
  readonly io: SigninIo
  readonly calls: Call[]
  readonly asked: string[]
  readonly volumes: Map<string, string>
  users: string[]
  answers: string[]
  terminal: boolean
  /** Exit codes for run calls, by the first two arguments joined with a space. */
  runCodes: Record<string, number>
  engineDown: boolean
}

function goodJson(name: string, agent: "claude" | "codex" | "antigravity" | "opencode" = "claude"): string {
  return JSON.stringify({ Name: name, Driver: "local", Options: null, Labels: labelsOf(UID, agent) })
}

function fake(): Fake {
  const calls: Call[] = []
  const asked: string[] = []
  const volumes = new Map<string, string>()
  const state: Omit<Fake, "io" | "calls" | "asked" | "volumes"> = {
    users: [],
    answers: [],
    terminal: true,
    runCodes: {},
    engineDown: false,
  }
  const self = {} as Fake
  Object.assign(self, state, { calls, asked, volumes })
  const io: SigninIo = {
    get terminal() {
      return self.terminal
    },
    ask: async (question) => {
      asked.push(question)
      return self.answers.shift() ?? ""
    },
    write: () => {},
    capture: async (program, args, env) => {
      calls.push({ kind: "capture", program, args, env })
      if (self.engineDown) return { code: 1, stdout: "" }
      if (args.join(" ") === LIST_VOLUMES_ARGS.join(" ")) return { code: 0, stdout: [...volumes.keys()].join("\n") }
      if (args[0] === "volume" && args[1] === "inspect") {
        const json = volumes.get(args[args.length - 1] ?? "")
        return json === undefined ? { code: 1, stdout: "" } : { code: 0, stdout: json }
      }
      if (args[0] === "ps") return { code: 0, stdout: self.users.join("\n") }
      return { code: 1, stdout: "" }
    },
    run: async (program, args, env) => {
      calls.push({ kind: "run", program, args, env })
      const code = self.runCodes[`${args[0]} ${args[1]}`] ?? 0
      if (args[0] === "volume" && args[1] === "create" && code === 0) {
        volumes.set(args[args.length - 1] ?? "", goodJson(args[args.length - 1] ?? ""))
      }
      if (args[0] === "volume" && args[1] === "rm" && code === 0) volumes.delete(args[2] ?? "")
      return code
    },
  }
  Object.assign(self, { io })
  return self
}

function options(f: Fake, overrides: Partial<SigninOptions> = {}): SigninOptions {
  return {
    engine: "podman",
    agent: "claude",
    uid: UID,
    gid: GID,
    image: "agents:1",
    words: [],
    env: ENV,
    suffix: "t1",
    io: f.io,
    ...overrides,
  }
}

const runs = (f: Fake) => f.calls.filter((call) => call.kind === "run").map((call) => call.args)
const captures = (f: Fake) => f.calls.filter((call) => call.kind === "capture")

describe("no terminal, no question, nothing run", () => {
  test("login without a terminal asks nothing and runs nothing", async () => {
    const f = fake()
    f.terminal = false
    f.answers = ["yes"]
    expect(await login(options(f))).toEqual({ status: "no-terminal" })
    expect(f.asked).toEqual([])
    expect(f.calls).toEqual([])
  })

  test("remove without a terminal asks nothing and runs nothing", async () => {
    const f = fake()
    f.terminal = false
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    expect(await removeSignin({ engine: "podman", agent: "claude", uid: UID, env: ENV, io: f.io })).toEqual({
      status: "no-terminal",
    })
    expect(f.calls).toEqual([])
  })
})

describe("the typed yes", () => {
  test("anything but yes declines, and nothing is created or run", async () => {
    for (const answer of ["", "y", "no", "yes please", "--yes"]) {
      const f = fake()
      f.answers = [answer]
      expect(await login(options(f))).toEqual({ status: "declined" })
      expect(runs(f)).toEqual([])
    }
  })

  test("remove needs the typed word yes, not y", async () => {
    const f = fake()
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    f.answers = ["y"]
    expect(await removeSignin({ engine: "docker", agent: "claude", uid: UID, env: ENV, io: f.io })).toEqual({
      status: "declined",
    })
    expect(runs(f)).toEqual([])
  })
})

describe("the arguments are checked before anything runs", () => {
  test("an engine other than podman or docker is refused", async () => {
    const f = fake()
    f.answers = ["yes"]
    await expect(login(options(f, { engine: "nerdctl" as "podman" }))).rejects.toThrow()
    expect(f.calls).toEqual([])
  })

  test("an agent that is not one of the four is refused", async () => {
    const f = fake()
    f.answers = ["yes"]
    await expect(login(options(f, { agent: "bash" as "claude" }))).rejects.toThrow()
    expect(f.calls).toEqual([])
  })

  test("an image name that could be an option or a shell word is refused", async () => {
    for (const image of ["-x", "a;rm -rf /", "agents 1", ""]) {
      const f = fake()
      f.answers = ["yes"]
      await expect(login(options(f, { image }))).rejects.toThrow()
      expect(f.calls).toEqual([])
    }
  })

  test("a user id that is not a whole number is refused, and no name is made from it", () => {
    expect(() => volumeName(-1, "claude")).toThrow()
    expect(() => volumeName(1.5, "claude")).toThrow()
    expect(() => volumeName(Number.NaN, "claude")).toThrow()
  })

  test("a word with a zero byte is refused", async () => {
    const f = fake()
    f.answers = ["yes"]
    await expect(login(options(f, { words: ["a\0b"] }))).rejects.toThrow()
    expect(f.calls).toEqual([])
  })
})

describe("first sign-in: create, give to the user, sign in", () => {
  test("the volume is made with the local driver and the three labels, and no options", async () => {
    const f = fake()
    f.answers = ["yes"]
    const result = await login(options(f))
    expect(result).toEqual({ status: "done", code: 0 })
    const create = createVolumeArgs(UID, "claude")
    expect(create).toEqual([
      "volume",
      "create",
      "--driver",
      "local",
      "--label",
      "yukioshi.managed=signin",
      "--label",
      "yukioshi.agent=claude",
      "--label",
      `yukioshi.owner=${UID}`,
      CLAUDE,
    ])
    expect(create).not.toContain("--opt")
    expect(runs(f)[0]).toEqual(create)
  })

  test("the ownership helper has no network, one mount, and only CHOWN", () => {
    const args = chownArgs({ engine: "docker", uid: UID, gid: GID, agent: "claude", image: "agents:1", suffix: "t1" })
    expect(args).toContain("--network=none")
    expect(args).toContain("--cap-drop=ALL")
    expect(args).toContain("--cap-add=CHOWN")
    expect(args.filter((arg) => arg.startsWith("--cap-add"))).toEqual(["--cap-add=CHOWN"])
    expect(args).toContain("--pull=never")
    expect(args).toContain("--read-only")
    expect(args).toContain("--security-opt=no-new-privileges")
    expect(args).toContain("--entrypoint=chown")
    expect(args).toContain("--user=0:0")
    expect(args.filter((arg) => arg.startsWith("--mount=") || arg.startsWith("-v") || arg === "--volume")).toEqual([
      `--mount=type=volume,source=${CLAUDE},target=/yukioshi/signin,volume-nocopy`,
    ])
    expect(args.some((arg) => arg.includes("type=bind"))).toBe(false)
    expect(args.indexOf("--")).toBeLessThan(args.indexOf("agents:1"))
    expect(args.slice(args.indexOf("agents:1") + 1)).toEqual([`${UID}:${GID}`, "/yukioshi/signin"])
  })

  test("the chown runs after the create, and the sign-in container runs last", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f))
    const sequence = runs(f).map((args) => `${args[0]} ${args[1]}`)
    // The volume of the sign-in, then its own throwaway HOME (made, given to the user, signed in, copied back, removed).
    expect(sequence).toEqual([
      "volume create",
      "run --rm",
      "volume create",
      "run --rm",
      "run --interactive",
      "run --rm",
      "volume rm",
    ])
  })

  test("only the kept files are copied back, from the throwaway HOME, and the throwaway volume is removed last", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f))
    const copy = runs(f).find((args) => args[0] === "run" && args.includes("sh"))
    expect(copy).toBeDefined()
    expect(copy).toContain(`--mount=type=volume,source=${HOME_T1},target=/from,readonly,volume-nocopy`)
    expect(copy).toContain(`--mount=type=volume,source=${CLAUDE},target=/to,volume-nocopy`)
    expect(copy).toContain("--network=none")
    expect(copy).toContain("--cap-drop=ALL")
    expect(copy?.slice(-1)).toEqual([".claude/.credentials.json"])
    expect(runs(f).at(-1)).toEqual(["volume", "rm", HOME_T1])
  })

  test("an agent with no kept file copies nothing back, and still removes its throwaway HOME", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f, { agent: "opencode" }))
    expect(runs(f).some((args) => args[0] === "run" && args.includes("sh"))).toBe(false)
    expect(runs(f).at(-1)).toEqual(["volume", "rm", homeVolumeName("t1")])
  })

  test("the sign-in container: one volume, no host folder, no host variables, job safety flags", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f))
    const run = signinRunArgs({ engine: "podman", uid: UID, gid: GID, agent: "claude", image: "agents:1", words: [], suffix: "t1", home: HOME_T1 })
    expect(run).toEqual(expect.arrayContaining(["--rm", "--tty", "--interactive", "--pull=never", "--read-only"]))
    expect(run).toContain("--cap-drop=ALL")
    expect(run).toContain("--security-opt=no-new-privileges")
    expect(run).toContain("--entrypoint=claude")
    expect(run).toContain("--name=yukioshi-signin-4242-claude-t1")
    expect(run).toEqual(expect.arrayContaining(["--label", "yukioshi.managed=signin", "--label", "yukioshi.owner=4242"]))
    // The container's HOME is the throwaway volume; the sign-in volume itself is never mounted into it.
    expect(run.filter((arg) => arg.startsWith("--mount="))).toEqual([
      `--mount=type=volume,source=${HOME_T1},target=/yukioshi/signin,volume-nocopy`,
    ])
    expect(run.some((arg) => arg.includes(`source=${CLAUDE},`))).toBe(false)
    expect(run.some((arg) => arg.includes("type=bind") || arg.startsWith("-v") || arg === "--volume")).toBe(false)
    expect(run.some((arg) => arg.startsWith("--network"))).toBe(false)
    expect(run.some((arg) => arg === "--privileged" || arg.startsWith("--cap-add") || arg === "--env-host")).toBe(false)
    expect(run.filter((arg) => arg.startsWith("--env="))).toEqual(["--env=HOME=/yukioshi/signin"])
    expect(run).toContain("--userns=keep-id:uid=4242,gid=4243")
    expect(run).toContain("--user=4242:4243")
  })

  test("the sign-in container gets only the engine variables from this computer, never the secrets", async () => {
    const f = fake()
    f.answers = ["yes"]
    const env = engineEnv({
      PATH: "/usr/bin",
      HOME: "/home/test",
      ANTHROPIC_API_KEY: "secret-one",
      GITHUB_TOKEN: "secret-two",
      OPENAI_API_KEY: "secret-three",
    })
    expect(env).toEqual({ PATH: "/usr/bin", HOME: "/home/test" })
    await login(options(f, { env }))
    for (const call of f.calls) {
      expect(Object.keys(call.env)).not.toContain("ANTHROPIC_API_KEY")
      expect(JSON.stringify(call.env)).not.toContain("secret")
    }
  })

  test("words after -- go to the program only, after the image, never before it", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f, { words: ["--privileged", "--mount=type=bind,source=/,target=/host", "--network=host"] }))
    const run = runs(f).find((args) => args[1] === "--interactive") ?? []
    const dash = run.indexOf("--")
    const image = run.indexOf("agents:1")
    expect(dash).toBeGreaterThan(-1)
    expect(image).toBe(dash + 1)
    expect(run.slice(image + 1)).toEqual(["--privileged", "--mount=type=bind,source=/,target=/host", "--network=host"])
    expect(run.slice(0, dash)).not.toContain("--privileged")
    expect(run.slice(0, dash).some((arg) => arg.includes("type=bind"))).toBe(false)
  })

  test("the engine receives the environment it was given, and runs with no shell", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f))
    for (const call of f.calls) {
      expect(call.program).toBe("podman")
      expect(call.env).toEqual(ENV)
    }
  })

  test("the interactive container's output is never captured: only the run path is used for it", async () => {
    const f = fake()
    f.answers = ["yes"]
    await login(options(f))
    expect(captures(f).some((call) => call.args[0] === "run")).toBe(false)
    expect(f.calls.find((call) => call.args[1] === "--interactive")?.kind).toBe("run")
  })

  test("a failed chown removes the volume it just made and runs no sign-in", async () => {
    const f = fake()
    f.answers = ["yes"]
    f.runCodes = { "run --rm": 1 }
    expect(await login(options(f))).toEqual({ status: "failed", code: 1 })
    expect(runs(f).at(-1)).toEqual(removeVolumeArgs(UID, "claude"))
    expect(f.volumes.has(CLAUDE)).toBe(false)
    expect(runs(f).some((args) => args[0] === "run" && args[1] === "--interactive")).toBe(false)
  })

  test("a failed create runs nothing else", async () => {
    const f = fake()
    f.answers = ["yes"]
    f.runCodes = { "volume create": 125 }
    expect(await login(options(f))).toEqual({ status: "failed", code: 125 })
    expect(runs(f)).toEqual([createVolumeArgs(UID, "claude")])
  })
})

describe("a volume that already exists", () => {
  test("no create and no chown: only the sign-in container runs", async () => {
    const f = fake()
    f.answers = ["yes"]
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    expect(await login(options(f))).toEqual({ status: "done", code: 0 })
    // No create or chown of the sign-in volume; the throwaway HOME is made, signed in, copied back and removed.
    expect(runs(f).some((args) => args[0] === "volume" && args[1] === "create" && args.includes(CLAUDE))).toBe(false)
    expect(runs(f).some((args) => args[1] === "--interactive")).toBe(true)
    expect(runs(f).at(-1)).toEqual(["volume", "rm", HOME_T1])
  })

  test("a volume with driver options, another driver, or a wrong label is refused before the question", async () => {
    const bad: string[] = [
      JSON.stringify({ Name: CLAUDE, Driver: "local", Options: { device: "/home/user", o: "bind", type: "none" }, Labels: labelsOf(UID, "claude") }),
      JSON.stringify({ Name: CLAUDE, Driver: "nfs", Options: null, Labels: labelsOf(UID, "claude") }),
      JSON.stringify({ Name: CLAUDE, Driver: "local", Options: null, Labels: { ...labelsOf(UID, "claude"), "yukioshi.owner": "1" } }),
      JSON.stringify({ Name: CLAUDE, Driver: "local", Options: null, Labels: { "yukioshi.managed": "signin" } }),
      JSON.stringify({ Name: CLAUDE, Driver: "local", Options: null }),
    ]
    for (const json of bad) {
      const f = fake()
      f.answers = ["yes"]
      f.volumes.set(CLAUDE, json)
      const result = await login(options(f))
      expect(result.status).toBe("refused")
      expect(f.asked).toEqual([])
      expect(runs(f)).toEqual([])
    }
  })

  test("a volume in use by another container is refused, and nothing is started", async () => {
    const f = fake()
    f.answers = ["yes"]
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    f.users = ["yukioshi-agent-1-2-3"]
    expect((await login(options(f))).status).toBe("refused")
    expect(runs(f)).toEqual([])
  })

  test("an engine that does not answer refuses; nothing is guessed", async () => {
    const f = fake()
    f.answers = ["yes"]
    f.engineDown = true
    expect((await login(options(f))).status).toBe("refused")
    expect(runs(f)).toEqual([])
  })
})

describe("the inspection", () => {
  test("a volume with the right driver, no options and the three labels passes", () => {
    expect(checkVolumeJson(goodJson(CLAUDE), UID, "claude")).toEqual({ ok: true })
    const podman = JSON.stringify({ Name: CLAUDE, Driver: "local", Options: {}, Labels: labelsOf(UID, "claude") })
    expect(checkVolumeJson(podman, UID, "claude")).toEqual({ ok: true })
  })

  test("a volume of another name or agent does not pass", () => {
    expect(checkVolumeJson(goodJson(CLAUDE, "codex"), UID, "claude").ok).toBe(false)
    expect(checkVolumeJson(JSON.stringify({ Name: "other", Driver: "local" }), UID, "claude").ok).toBe(false)
  })
})

describe("remove", () => {
  test("only the exact volume is removed, by one command with no force and no prune", async () => {
    const f = fake()
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    f.answers = ["yes"]
    expect(await removeSignin({ engine: "podman", agent: "claude", uid: UID, env: ENV, io: f.io })).toEqual({
      status: "done",
      code: 0,
    })
    expect(runs(f)).toEqual([["volume", "rm", CLAUDE]])
    expect(JSON.stringify(f.calls)).not.toContain("--force")
    expect(JSON.stringify(f.calls)).not.toContain("prune")
    expect(f.volumes.has(CLAUDE)).toBe(false)
  })

  test("a volume in use is refused, and a bad volume is refused", async () => {
    const used = fake()
    used.volumes.set(CLAUDE, goodJson(CLAUDE))
    used.users = ["yukioshi-signin-4242-claude-x"]
    used.answers = ["yes"]
    expect((await removeSignin({ engine: "podman", agent: "claude", uid: UID, env: ENV, io: used.io })).status).toBe("refused")
    expect(runs(used)).toEqual([])

    const bad = fake()
    bad.volumes.set(CLAUDE, JSON.stringify({ Name: CLAUDE, Driver: "local", Options: { device: "/" }, Labels: labelsOf(UID, "claude") }))
    bad.answers = ["yes"]
    expect((await removeSignin({ engine: "podman", agent: "claude", uid: UID, env: ENV, io: bad.io })).status).toBe("refused")
    expect(runs(bad)).toEqual([])
  })

  test("a volume that is absent is reported and nothing is asked", async () => {
    const f = fake()
    expect(await removeSignin({ engine: "podman", agent: "claude", uid: UID, env: ENV, io: f.io })).toEqual({ status: "absent" })
    expect(f.asked).toEqual([])
  })

  test("the removal command itself is the engine's, with the exact name", () => {
    expect(removeVolumeArgs(UID, "codex")).toEqual(["volume", "rm", "yukioshi-signin-4242-codex"])
  })
})

describe("status", () => {
  test("per agent, storage and use and inspection; only listings and inspection are called", async () => {
    const f = fake()
    f.volumes.set(CLAUDE, goodJson(CLAUDE))
    f.users = []
    const lines: string[] = []
    const io: SigninIo = { ...f.io, write: (line) => lines.push(line) }
    expect(await signinStatus({ engine: "podman", uid: UID, env: ENV, io })).toEqual({ status: "done", code: 0 })
    expect(lines[0]).toBe("claude: storage present; in use: no; inspection: passes")
    expect(lines).toContain("codex: storage absent; in use: no; inspection: not checked")
    expect(lines.at(-1)).toContain("cannot say whether you are signed in")
    expect(f.calls.every((call) => call.kind === "capture")).toBe(true)
    expect(f.calls.some((call) => call.args[0] === "run" || call.args[0] === "start")).toBe(false)
  })

  test("an engine that does not answer ends the status with a refusal", async () => {
    const f = fake()
    f.engineDown = true
    expect((await signinStatus({ engine: "docker", uid: UID, env: ENV, io: f.io })).status).toBe("refused")
  })
})

describe("nothing outside the CLI command reaches these commands", () => {
  test("only the CLI handlers and the CLI wiring import the sign-in modules", () => {
    const cli = path.resolve(import.meta.dir, "..")
    const allowed = [
      path.join(cli, "agents", "vm-signin.ts"),
      path.join(cli, "agents", "vm-signin-run.ts"),
      path.join(cli, "agents", "vm-signin.test.ts"),
      path.join(cli, "commands", "handlers", "debug", "vm-signin", "login.ts"),
      path.join(cli, "commands", "handlers", "debug", "vm-signin", "status.ts"),
      path.join(cli, "commands", "handlers", "debug", "vm-signin", "remove.ts"),
      path.join(cli, "index.ts"),
      path.join(cli, "commands", "commands.ts"),
    ]
    const importers: string[] = []
    const walk = (dir: string) => {
      for (const entry of readdirSync(dir)) {
        const full = path.join(dir, entry)
        if (statSync(full).isDirectory()) walk(full)
        else if (full.endsWith(".ts") && /vm-signin/.test(readFileSync(full, "utf8"))) importers.push(full)
      }
    }
    // Every source tree that could hold project-driven code: the CLI, the core package and the agents package.
    const trees = [path.join(cli, "src"), path.resolve(cli, "..", "core", "src"), path.resolve(cli, "..", "agents", "src")]
    for (const tree of trees) if (existsSync(tree)) walk(tree)
    expect(importers.filter((file) => !allowed.includes(file))).toEqual([])
  })

  test("the sign-in module has no option that skips the typed yes", () => {
    const source = readFileSync(path.join(import.meta.dir, "vm-signin.ts"), "utf8")
    expect(source).not.toMatch(/\byes\s*:\s*boolean/)
    expect(source).not.toMatch(/--yes|--force|volume prune|"prune"/)
  })

  test("the labels of the sign-in are not the job's label", () => {
    expect(labelsOf(UID, "claude")["yukioshi.managed"]).toBe("signin")
    expect(Object.values(labelsOf(UID, "claude"))).not.toContain("agent")
  })
})

describe("the package wiring", () => {
  test("the three commands exist in the spec", () => {
    const commands = readFileSync(path.resolve(import.meta.dir, "..", "commands", "commands.ts"), "utf8")
    expect(commands).toContain('Spec.make("vm-signin"')
    expect(commands).toContain('Spec.make("login"')
    expect(commands).toContain('Spec.make("status"')
    expect(commands).toContain('Spec.make("remove"')
  })
})
