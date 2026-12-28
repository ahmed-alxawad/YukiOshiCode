// The sign-in of the optional VM's agents, for `yukioshi debug vm-signin login|status|remove`. Each agent has one
// volume per user, which holds what the user signed in with. The user signs in once, inside a container, in their
// own terminal. YukiOshi never reads, copies or forwards what is in the volume.
//
// Pure: the terminal, the question and the engine are passed in (SigninIo), so the tests use a fake engine and no
// shell is involved. Only the CLI command reaches this module; no project file, job, agent or model can.
import { checkImageName, type VmEngine } from "./vm-image"
import { KEPT, copyArgs, createHomeArgs, homeVolumeName, keptLines, removeHomeArgs } from "./vm-signin-home"

export const SIGNIN_AGENTS = ["claude", "codex", "antigravity", "opencode"] as const
export type SigninAgent = (typeof SIGNIN_AGENTS)[number]

/** The bare program each agent runs inside the image. */
export const AGENT_PROGRAM: Readonly<Record<SigninAgent, string>> = {
  claude: "claude",
  codex: "codex",
  antigravity: "agy",
  opencode: "opencode",
}

/** Where the volume is mounted in the sign-in container; it is also that container's home folder. */
export const SIGNIN_MOUNT = "/yukioshi/signin"

/** Every name the engine client keeps from this computer: the same few the jobs keep. Nothing else is forwarded. */
const ENGINE_ENV_NAMES = [
  "PATH",
  "HOME",
  "XDG_RUNTIME_DIR",
  "DOCKER_HOST",
  "DOCKER_CONFIG",
  "DOCKER_CONTEXT",
  "CONTAINER_HOST",
  "CONTAINER_CONNECTION",
]

/** Same limits as the default job limits (memory 4096 MB, 2 CPUs, 512 processes). */
const SIGNIN_LIMITS = ["--pids-limit=512", "--memory=4096m", "--memory-swap=4096m", "--cpus=2"]

export type EngineEnv = Readonly<Record<string, string>>

export interface EngineOutput {
  readonly code: number
  readonly stdout: string
}

/** Everything the module does to the outside world goes through these functions. */
export interface SigninIo {
  /** True only when both standard input and standard output are a terminal. */
  readonly terminal: boolean
  readonly ask: (question: string) => Promise<string>
  readonly write: (line: string) => void
  /** An engine command whose standard output is read here: listings and inspection only. */
  readonly capture: (program: string, args: readonly string[], env: EngineEnv) => Promise<EngineOutput>
  /** An engine command with the terminal inherited: the container's output goes straight to the terminal. */
  readonly run: (program: string, args: readonly string[], env: EngineEnv) => Promise<number>
}

export function checkEngine(engine: string): asserts engine is VmEngine {
  if (engine !== "podman" && engine !== "docker") throw new Error(`"${engine}" is not an engine (podman or docker)`)
}

export function checkAgent(agent: string): asserts agent is SigninAgent {
  if (!(SIGNIN_AGENTS as readonly string[]).includes(agent)) {
    throw new Error(`"${agent}" is not an agent for the sign-in (${SIGNIN_AGENTS.join(", ")})`)
  }
}

export function checkUid(uid: number): void {
  if (!Number.isInteger(uid) || uid < 0 || uid > 4294967294) throw new Error("the user id is not valid")
}

function checkWords(words: readonly string[]): void {
  if (words.some((word) => word.includes("\0"))) throw new Error("a word after -- has a zero byte")
}

/** The engine environment: only the names listed above, and only when they are set. */
export function engineEnv(source: Readonly<Record<string, string | undefined>>): EngineEnv {
  const env: Record<string, string> = {}
  for (const name of ENGINE_ENV_NAMES) {
    const value = source[name]
    if (value !== undefined) env[name] = value
  }
  return env
}

export function volumeName(uid: number, agent: SigninAgent): string {
  checkUid(uid)
  return `yukioshi-signin-${uid}-${agent}`
}

/** The labels of the volume and of the containers of the sign-in. The jobs' label is a different one. */
export function labelsOf(uid: number, agent: SigninAgent): Readonly<Record<string, string>> {
  return { "yukioshi.managed": "signin", "yukioshi.agent": agent, "yukioshi.owner": String(uid) }
}

function labelFlags(uid: number, agent: SigninAgent): string[] {
  return Object.entries(labelsOf(uid, agent)).flatMap(([key, value]) => ["--label", `${key}=${value}`])
}

/** The one volume a container gets: the throwaway HOME, mounted at the place the program calls its home. */
function mountOf(volume: string): string {
  return `--mount=type=volume,source=${volume},target=${SIGNIN_MOUNT},volume-nocopy`
}

/** The user the container runs as. Podman keeps the user's own ids; Docker uses them directly. */
function userFlags(engine: VmEngine, uid: number, gid: number): string[] {
  return engine === "podman"
    ? [`--userns=keep-id:uid=${uid},gid=${gid}`, `--user=${uid}:${gid}`]
    : [`--user=${uid}:${gid}`]
}

// The engine commands. Each returns only the arguments; the engine name is the program that runs them.

export const LIST_VOLUMES_ARGS: readonly string[] = ["volume", "ls", "--format", "{{.Name}}"]

export function createVolumeArgs(uid: number, agent: SigninAgent): string[] {
  return ["volume", "create", "--driver", "local", ...labelFlags(uid, agent), volumeName(uid, agent)]
}

export function inspectVolumeArgs(uid: number, agent: SigninAgent): string[] {
  return ["volume", "inspect", "--format", "{{json .}}", volumeName(uid, agent)]
}

/** Plain removal: the engine refuses to remove a volume that a container still uses. */
export function removeVolumeArgs(uid: number, agent: SigninAgent): string[] {
  return ["volume", "rm", volumeName(uid, agent)]
}

/** Every container, running or stopped, that uses the volume. */
export function usersOfVolumeArgs(uid: number, agent: SigninAgent): string[] {
  return ["ps", "--all", "--filter", `volume=${volumeName(uid, agent)}`, "--format", "{{.Names}}"]
}

/**
 * Once, when the volume is made: a container with no network and no other mount, all capabilities dropped but
 * CHOWN, that gives the empty volume to the user. The image is the one the user chose; nothing is pulled.
 */
export function chownArgs(o: {
  readonly engine: VmEngine
  readonly uid: number
  readonly gid: number
  readonly agent: SigninAgent
  readonly image: string
  readonly suffix: string
  /** The volume given to the user; the sign-in volume when absent. */
  readonly volume?: string
}): string[] {
  const owner = o.engine === "podman" ? userFlags(o.engine, o.uid, o.gid) : ["--user=0:0"]
  return [
    "run",
    "--rm",
    "--pull=never",
    `--name=yukioshi-signin-${o.uid}-${o.agent}-chown-${o.suffix}`,
    ...labelFlags(o.uid, o.agent),
    "--network=none",
    "--read-only",
    "--cap-drop=ALL",
    "--cap-add=CHOWN",
    "--security-opt=no-new-privileges",
    "--pids-limit=64",
    "--memory=256m",
    "--memory-swap=256m",
    "--cpus=1",
    "--entrypoint=chown",
    ...owner,
    mountOf(o.volume ?? volumeName(o.uid, o.agent)),
    "--",
    o.image,
    `${o.uid}:${o.gid}`,
    SIGNIN_MOUNT,
  ]
}

/**
 * The sign-in container: the agent's program, this one volume, no project, no folder of this computer, no variable
 * of this computer, the job's safety flags. The engine's normal network (no `--network` flag). The words after
 * `--` go to the program only: they come after the image, so the engine never reads them as its own options.
 */
export function signinRunArgs(o: {
  readonly engine: VmEngine
  readonly uid: number
  readonly gid: number
  readonly agent: SigninAgent
  readonly image: string
  readonly words: readonly string[]
  readonly suffix: string
  /** The throwaway HOME of this sign-in; the sign-in volume is never mounted into the container. */
  readonly home: string
}): string[] {
  return [
    "run",
    "--interactive",
    "--tty",
    "--rm",
    "--init",
    "--pull=never",
    `--name=yukioshi-signin-${o.uid}-${o.agent}-${o.suffix}`,
    ...labelFlags(o.uid, o.agent),
    `--entrypoint=${AGENT_PROGRAM[o.agent]}`,
    `--workdir=${SIGNIN_MOUNT}`,
    "--read-only",
    "--tmpfs=/tmp:rw,nosuid,nodev,size=512m",
    "--cap-drop=ALL",
    "--security-opt=no-new-privileges",
    ...SIGNIN_LIMITS,
    ...userFlags(o.engine, o.uid, o.gid),
    `--env=HOME=${SIGNIN_MOUNT}`,
    mountOf(o.home),
    "--",
    o.image,
    ...o.words,
  ]
}

export type Check = { readonly ok: true } | { readonly ok: false; readonly why: string }

/** The inspection of an existing volume: a local volume with no driver options and the three labels of this user and agent. */
export function checkVolumeJson(json: string, uid: number, agent: SigninAgent): Check {
  const refused = (why: string): Check => ({ ok: false, why })
  let info: unknown
  try {
    info = JSON.parse(json)
  } catch {
    return refused("the engine did not describe the volume")
  }
  if (typeof info !== "object" || info === null) return refused("the engine did not describe the volume")
  const volume = info as { Name?: unknown; Driver?: unknown; Options?: unknown; Labels?: unknown }
  if (volume.Name !== volumeName(uid, agent)) return refused("the volume has another name")
  if (volume.Driver !== "local") return refused(`the driver is ${String(volume.Driver)}, not local`)
  if (volume.Options !== undefined && volume.Options !== null) {
    if (typeof volume.Options !== "object" || Object.keys(volume.Options).length > 0) {
      return refused("the volume has driver options; it could open a folder of this computer")
    }
  }
  const labels = volume.Labels
  if (typeof labels !== "object" || labels === null) return refused("the volume has no labels")
  for (const [key, value] of Object.entries(labelsOf(uid, agent))) {
    if ((labels as Record<string, unknown>)[key] !== value) return refused(`the label ${key} is missing or wrong`)
  }
  return { ok: true }
}

/** Parses a volume inspection; a volume the engine cannot describe is refused, never guessed at. */
export interface VolumeState {
  readonly present: boolean
  /** Undefined when the volume is absent. */
  readonly check: Check | undefined
  /** Containers, running or stopped, that use the volume. */
  readonly users: readonly string[]
}

/** The engine did not answer; the commands refuse and say so, they never guess. */
export class EngineUnavailable extends Error {
  constructor() {
    super("the engine did not answer")
  }
}

export async function readVolumeState(
  io: SigninIo,
  engine: VmEngine,
  env: EngineEnv,
  uid: number,
  agent: SigninAgent,
): Promise<VolumeState> {
  const listed = await io.capture(engine, LIST_VOLUMES_ARGS, env)
  if (listed.code !== 0) throw new EngineUnavailable()
  const name = volumeName(uid, agent)
  const present = listed.stdout.split("\n").some((line) => line.trim() === name)
  if (!present) return { present, check: undefined, users: [] }
  const inspected = await io.capture(engine, inspectVolumeArgs(uid, agent), env)
  const check: Check =
    inspected.code !== 0 ? { ok: false, why: "the engine could not inspect the volume" } : checkVolumeJson(inspected.stdout, uid, agent)
  const ps = await io.capture(engine, usersOfVolumeArgs(uid, agent), env)
  if (ps.code !== 0) throw new EngineUnavailable()
  const users = ps.stdout.split("\n").map((line) => line.trim()).filter((line) => line !== "")
  return { present, check, users }
}

export type SigninResult =
  | { readonly status: "done"; readonly code: number }
  | { readonly status: "declined" }
  | { readonly status: "no-terminal" }
  | { readonly status: "refused"; readonly why: string }
  | { readonly status: "failed"; readonly code: number }
  | { readonly status: "absent" }

/** Only the word yes, typed at the terminal, starts a sign-in or removes a volume. */
export function isTypedYes(answer: string): boolean {
  return /^yes$/i.test(answer.trim())
}

function refuse(io: SigninIo, why: string): SigninResult {
  io.write(why)
  return { status: "refused", why }
}

const NO_TERMINAL = "No terminal: nothing was started or removed. Run this command in a terminal to answer."

export function explanationLines(o: { readonly agent: SigninAgent; readonly engine: VmEngine; readonly uid: number }): string[] {
  const name = volumeName(o.uid, o.agent)
  return [
    `This starts the ${AGENT_PROGRAM[o.agent]} program in a container so you can sign in to ${o.agent} once.`,
    `The container's HOME is a new volume for this sign-in, mounted at ${SIGNIN_MOUNT}; it is removed afterwards. No`,
    `project folder, no folder of this computer and no variables of this computer are given to it. The sign-in volume ${name}`,
    "is not mounted into the container; only the kept files are copied from and to it.",
    "Network: the container uses your engine's normal network during this sign-in only, because the vendor's sign-in",
    "addresses are not on the job's list. Jobs keep their own network rules.",
    "The program may print an address. You can open it in your own browser if you want to. YukiOshi never opens a",
    "page, and it does not read what the program prints or what you type.",
    ...keptLines(o.agent),
    "Only a sign-in that works through a callback to localhost is not expected to work this way (not tested with a real program).",
    `To remove it later: yukioshi debug vm-signin remove ${o.agent} --engine ${o.engine}`,
  ]
}

export interface SigninOptions {
  readonly engine: VmEngine
  readonly agent: SigninAgent
  readonly uid: number
  readonly gid: number
  readonly image: string
  readonly words: readonly string[]
  readonly env: EngineEnv
  readonly suffix: string
  readonly io: SigninIo
}

/** Signs an agent in once: creates and gives the volume to the user if needed, then runs the sign-in container. */
export async function login(o: SigninOptions): Promise<SigninResult> {
  checkEngine(o.engine)
  checkAgent(o.agent)
  checkImageName(o.image)
  checkUid(o.uid)
  checkWords(o.words)
  if (!o.io.terminal) {
    o.io.write(NO_TERMINAL)
    return { status: "no-terminal" }
  }

  const name = volumeName(o.uid, o.agent)
  let state: VolumeState
  try {
    state = await readVolumeState(o.io, o.engine, o.env, o.uid, o.agent)
  } catch (error) {
    if (error instanceof EngineUnavailable) return refuse(o.io, `${error.message}. Nothing was started.`)
    throw error
  }
  if (state.check && !state.check.ok) return refuse(o.io, `The volume ${name} is refused: ${state.check.why}. Nothing was started.`)
  if (state.users.length > 0) {
    return refuse(
      o.io,
      `The volume ${name} is in use by ${state.users.join(", ")}. Two programs refreshing one sign-in can sign you out. Nothing was started.`,
    )
  }

  for (const line of explanationLines(o)) o.io.write(line)
  const answer = await o.io.ask(`Type yes to start the sign-in for ${o.agent}: `)
  if (!isTypedYes(answer)) {
    o.io.write("Not started.")
    return { status: "declined" }
  }

  if (!state.present) {
    const created = await o.io.run(o.engine, createVolumeArgs(o.uid, o.agent), o.env)
    if (created !== 0) return { status: "failed", code: created }
    const chowned = await o.io.run(o.engine, chownArgs(o), o.env)
    if (chowned !== 0) {
      // A volume the user cannot write to would break every later sign-in, so this one is taken away again.
      await o.io.run(o.engine, removeVolumeArgs(o.uid, o.agent), o.env)
      return { status: "failed", code: chowned }
    }
  }

  // The program's HOME is a new volume of its own for this sign-in. Only the kept files are copied back to the
  // sign-in volume afterwards; the throwaway volume is removed in every case.
  const home = homeVolumeName(o.suffix)
  try {
    const made = await o.io.run(o.engine, createHomeArgs(home), o.env)
    if (made !== 0) return { status: "failed", code: made }
    const homeChowned = await o.io.run(o.engine, chownArgs({ ...o, volume: home }), o.env)
    if (homeChowned !== 0) return { status: "failed", code: homeChowned }
    const code = await o.io.run(o.engine, signinRunArgs({ ...o, home }), o.env)
    if (KEPT[o.agent].length > 0) {
      const stored = await o.io.run(
        o.engine,
        copyArgs({ ...o, from: home, to: volumeName(o.uid, o.agent) }),
        o.env,
      )
      if (stored !== 0) o.io.write(`The sign-in was not kept: the copy of the kept files failed. The previous one is kept.`)
    }
    return { status: "done", code }
  } finally {
    await o.io.run(o.engine, removeHomeArgs(home), o.env)
  }
}

/** Removes the volume of one agent after a typed yes. Refused while in use, and for a volume that fails the check. */
export async function removeSignin(o: {
  readonly engine: VmEngine
  readonly agent: SigninAgent
  readonly uid: number
  readonly env: EngineEnv
  readonly io: SigninIo
}): Promise<SigninResult> {
  checkEngine(o.engine)
  checkAgent(o.agent)
  checkUid(o.uid)
  if (!o.io.terminal) {
    o.io.write(NO_TERMINAL)
    return { status: "no-terminal" }
  }

  const name = volumeName(o.uid, o.agent)
  let state: VolumeState
  try {
    state = await readVolumeState(o.io, o.engine, o.env, o.uid, o.agent)
  } catch (error) {
    if (error instanceof EngineUnavailable) return refuse(o.io, `${error.message}. Nothing was removed.`)
    throw error
  }
  if (!state.present) {
    o.io.write(`${name}: nothing to remove`)
    return { status: "absent" }
  }
  if (state.check && !state.check.ok) return refuse(o.io, `The volume ${name} is refused: ${state.check.why}. Nothing was removed.`)
  if (state.users.length > 0) {
    return refuse(o.io, `The volume ${name} is in use by ${state.users.join(", ")}. Nothing was removed.`)
  }

  o.io.write(`This deletes the volume ${name}: the sign-in of ${o.agent} and everything else in it, such as its settings.`)
  o.io.write("You will have to sign in again before the next job of this agent.")
  const answer = await o.io.ask(`Type yes to remove ${name}: `)
  if (!isTypedYes(answer)) {
    o.io.write("Not removed.")
    return { status: "declined" }
  }
  const code = await o.io.run(o.engine, removeVolumeArgs(o.uid, o.agent), o.env)
  return code === 0 ? { status: "done", code } : { status: "failed", code }
}

/** Per agent: storage present or not, in use or not, and whether the inspection passes. Never looks inside. */
export async function signinStatus(o: {
  readonly engine: VmEngine
  readonly uid: number
  readonly env: EngineEnv
  readonly io: SigninIo
}): Promise<SigninResult> {
  checkEngine(o.engine)
  checkUid(o.uid)
  try {
    for (const agent of SIGNIN_AGENTS) {
      const state = await readVolumeState(o.io, o.engine, o.env, o.uid, agent)
      const storage = state.present ? "present" : "absent"
      const use = state.users.length > 0 ? `yes (${state.users.join(", ")})` : "no"
      const check = state.check === undefined ? "not checked" : state.check.ok ? "passes" : `refused: ${state.check.why}`
      o.io.write(`${agent}: storage ${storage}; in use: ${use}; inspection: ${check}`)
      for (const line of keptLines(agent)) o.io.write(line)
    }
  } catch (error) {
    if (error instanceof EngineUnavailable) return refuse(o.io, `${error.message}. No status was read.`)
    throw error
  }
  o.io.write("Status never looks inside a volume, so it cannot say whether you are signed in.")
  return { status: "done", code: 0 }
}
