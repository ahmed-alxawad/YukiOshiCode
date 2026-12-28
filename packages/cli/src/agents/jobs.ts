// `yukioshi jobs`: the words of the background agents command, as a thin client. The words become one core
// request (request-words.ts), the core checks it (request.ts) and runs it (run.ts) through the backend client.
// A start is built with core's startSpec and sent with core's actions, so it adds only the session choice.
// Nothing here decides anything about jobs. Exit codes: 0 done, 1 the backend or the request failed, 2 usage.

import { Effect } from "effect"
import { widerNetwork, type AgentKind, type AgentsClient, type JobInfo, type JobSpec, type Network, type SessionChoice, type SessionListing } from "@yukioshi/agents"
import * as Actions from "@yukioshi/core/background-agents/actions"
import { briefAnswer, type BriefAction } from "@yukioshi/core/background-agents/answer"
import { FINISHED_PAGE, jobPages, listJobs } from "@yukioshi/core/background-agents/list"
import { inProject, startSpec } from "@yukioshi/core/background-agents/job"
import { renderAgents, renderJob, renderJobs, renderPlan, renderResult } from "@yukioshi/core/background-agents/format"
import type { Settings } from "@yukioshi/core/background-agents/interface"
import { parseRequest } from "@yukioshi/core/background-agents/request"
import { followJob } from "@yukioshi/core/background-agents/notify"
import { ACTIONS, toRequest, type Action, type Flags } from "@yukioshi/core/background-agents/request-words"
import { run, type RunContext } from "@yukioshi/core/background-agents/run"
import { networkOf, policyOf } from "@yukioshi/core/background-agents/setup"
import { runStdin } from "@yukioshi/core/background-agents/stdin"
import type { Mode } from "@yukioshi/core/permission/mode"
import { NOT_PAUSED, refusalWhilePaused, type PauseState } from "@yukioshi/core/background-agents/pause"
import { readUsage, renderUsage, type UsageView } from "./usage"

export class UsageError extends Error {}

const USAGE =
  "usage: yukioshi jobs run <claude|codex|agy|opencode> [text] [--new | --session <id> [--fork | --take] | --pick] [--network off|service|full] [--model m] [--title t] [--worktree] | start [text] [--agent a] [--model m] [--title t] [--worktree] [--docker] | list [--all | --agents] | answer <job> <request> allow|deny [--scope once|session] [--option id] [--text t] | send <job> <text> [--mode steer|queue] | stop <job> | status <job> | result <job> | rename <job> <title> | wait <job>... [--seconds n] | resume <job> [text] | usage [agent] [--fresh] | plan [prompt] [--agent a] [--model m] | attach <job> | pause | unpause | service install|remove|status [--yes] | --stdin   [--json] [--mode manual|auto|auto-all|plan|review]"

export const MODES: readonly Mode[] = ["manual", "auto", "auto-all", "plan", "review"]
/** The modes of a message to a running job: steer it now, or queue it after the turn. */
const SEND_MODES = ["steer", "queue"]
const NETWORKS = ["off", "service", "full"]

/** The short names of the command's agents, and the names the backend knows them by. `auto` is the default agent. */
const AGENT_NAMES: Record<string, AgentKind> = {
  claude: "claude",
  codex: "codex",
  agy: "antigravity",
  antigravity: "antigravity",
  opencode: "opencode",
}

const VALUE_FLAGS = new Set(["--agent", "--mode", "--session", "--model", "--title", "--seconds", "--scope", "--option", "--text", "--network"])
const SWITCHES = new Set(["--json", "--new", "--pick", "--stdin", "--worktree", "--fresh", "--all", "--yes", "--agents", "--fork", "--take", "--docker"])

export interface ParsedJobs {
  readonly action: Action | "attach" | "stdin" | "pause" | "unpause"
  readonly args: string[]
  readonly flags: Flags
  readonly json: boolean
  readonly mode: Mode
  /** `new`, `pick`, or the id given with `--session`. Only a start uses it. */
  readonly session?: string
  /** With `--session <id>`: `fork` starts a new session from it, `take` takes it over (it may be open elsewhere). */
  readonly sessionMode?: "fork" | "take"
  /** `--yes`: the service install and remove change the system; without it they only say what they would do. */
  readonly yes: boolean
  /** `list --agents`: the agents and what each can do, as the 1.19.6 command listed them. */
  readonly agents: boolean
  /** `--docker` typed by the user: the job runs in the container. Never set by a project or a model. */
  readonly docker: boolean
}

/** Reads the words of the command. A usage error names the words it expects. */
export function parseJobsArgs(argv: readonly string[]): ParsedJobs {
  const words: string[] = []
  const values = new Map<string, string>()
  const switches = new Set<string>()
  for (let index = 0; index < argv.length; index++) {
    const word = argv[index]!
    if (SWITCHES.has(word)) switches.add(word)
    else if (VALUE_FLAGS.has(word)) {
      const value = argv[++index]
      if (value === undefined || value === "") throw new UsageError(`${word} needs a value after it`)
      values.set(word, value)
    } else words.push(word)
  }
  const [name = "", ...rest] = words
  // `auto` is the default agent: no name is sent.
  if (values.get("--agent") === "auto") values.delete("--agent")
  const seconds = values.has("--seconds") ? Number(values.get("--seconds")) : undefined
  if (seconds !== undefined && (!Number.isInteger(seconds) || seconds < 0 || seconds > 600)) {
    throw new UsageError("--seconds takes a whole number from 0 to 600")
  }
  const network = values.get("--network")
  if (network !== undefined && !NETWORKS.includes(network)) {
    throw new UsageError(`--network takes off, service or full, not ${JSON.stringify(network)}`)
  }
  const mode = values.get("--mode") ?? "manual"
  if (name === "send") {
    if (values.has("--mode") && !SEND_MODES.includes(mode)) throw new UsageError(`--mode takes steer or queue for send, not ${JSON.stringify(mode)}`)
  } else if (!MODES.includes(mode as Mode)) {
    throw new UsageError(`--mode takes one of ${MODES.join(", ")}, not ${JSON.stringify(mode)}`)
  }
  const agent = values.get("--agent")
  const flags: Flags = {
    ...(agent === undefined ? {} : { agent: AGENT_NAMES[agent] ?? agent }),
    ...(values.has("--model") ? { model: values.get("--model") } : {}),
    ...(values.has("--title") ? { title: values.get("--title") } : {}),
    ...(switches.has("--worktree") ? { worktree: true } : {}),
    ...(seconds === undefined ? {} : { seconds }),
    ...(values.has("--scope") ? { scope: values.get("--scope") } : {}),
    ...(values.has("--option") ? { option: values.get("--option") } : {}),
    ...(values.has("--text") ? { text: values.get("--text") } : {}),
    ...(network === undefined ? {} : { network }),
    ...(switches.has("--fresh") ? { fresh: true } : {}),
    ...(switches.has("--all") ? { all: true } : {}),
    ...(name === "send" && values.has("--mode") ? { mode } : {}),
  }
  const session = values.get("--session") ?? (switches.has("--new") ? "new" : switches.has("--pick") ? "pick" : undefined)
  const sessionMode: "fork" | "take" | undefined = switches.has("--fork") ? "fork" : switches.has("--take") ? "take" : undefined
  if (sessionMode !== undefined && (values.get("--session") === undefined || switches.has("--new") || switches.has("--pick"))) {
    throw new UsageError(`Use ${sessionMode === "fork" ? "--fork" : "--take"} together with --session <id>. Run with --pick to see the session ids.`)
  }
  const common = {
    json: switches.has("--json"),
    mode: mode as Mode,
    yes: switches.has("--yes"),
    agents: switches.has("--agents"),
    docker: switches.has("--docker"),
    sessionMode,
  }
  if (switches.has("--stdin")) return { action: "stdin", args: [], flags, ...common }
  if (name === "pause" || name === "unpause") return { action: name, args: [], flags, ...common }
  if (name === "attach") {
    if (!rest[0]) throw new UsageError(USAGE)
    return { action: "attach", args: rest, flags, ...common }
  }
  if (name === "run") {
    const picked = AGENT_NAMES[rest[0] ?? ""]
    if (!rest[0]) throw new UsageError("Name the agent first, for example: yukioshi jobs run claude \"your task\". Agents: claude, codex, antigravity (agy), opencode.")
    if (!picked) throw new UsageError(`Unknown agent ${JSON.stringify(rest[0])}. Choose one of: claude, codex, antigravity (agy), opencode.`)
    return { action: "start", args: rest.slice(1), flags: { ...flags, agent: picked }, session, ...common }
  }
  if (name === "start") return { action: "start", args: rest, flags, session, ...common }
  if (name === "usage" && rest[0] !== undefined && rest[0] !== "auto" && AGENT_NAMES[rest[0]] === undefined) {
    throw new UsageError(`Unknown agent ${JSON.stringify(rest[0])}. Choose one of: claude, codex, antigravity (agy), opencode, or auto.`)
  }
  if (!(ACTIONS as readonly string[]).includes(name)) throw new UsageError(USAGE)
  return { action: name as Action, args: rest, flags, ...common }
}

export interface JobsDeps {
  readonly client: AgentsClient
  readonly settings: Settings
  readonly directory: string
  readonly isTerminal: boolean
  /** Picks one session of the listing; undefined when the user picks none. Used only with a terminal. */
  readonly choose?: (listing: SessionListing) => Promise<string | undefined>
  readonly signal?: AbortSignal
  readonly out: (text: string) => void
  readonly err: (text: string) => void
  /** The user's pause: read before new work, written by pause and unpause. Missing in tests: not paused. */
  readonly pause?: { readonly read: () => Promise<PauseState>; readonly write: (paused: boolean) => Promise<PauseState> }
  /** A yes or no question to the user at the terminal. Missing means no. */
  readonly confirm?: (question: string) => Promise<boolean>
}

/**
 * Why a command is refused without a terminal, or undefined when it may run. An agent's own shell has no terminal: it must
 * not answer its job's questions or widen a job's network. A `network` setting in the user's config still applies.
 * (`--stdin` is checked in core: its answers are refused without a terminal, its network levels are narrowed.)
 */
export function refusalOf(parsed: ParsedJobs, isTerminal: boolean): string | undefined {
  if (parsed.action === "unpause") return unpauseRefusal(isTerminal)
  if (isTerminal) return undefined
  if (parsed.action === "answer") {
    return "jobs answer needs a terminal: only you can answer a job's questions. Answer from your own terminal or in the TUI."
  }
  if (parsed.flags.network === "full") {
    return "--network full needs a terminal: only you can widen a job's network on the command line. A `network` setting in your config still applies."
  }
  return undefined
}

/** Runs one `jobs` command and returns its exit code. */
export async function runJobs(argv: readonly string[], deps: JobsDeps): Promise<number> {
  let parsed: ParsedJobs
  try {
    parsed = parseJobsArgs(argv)
  } catch (error) {
    deps.err(error instanceof Error ? error.message : String(error))
    return 2
  }
  const refused = refusalOf(parsed, deps.isTerminal)
  if (refused !== undefined) {
    deps.err(refused)
    return 2
  }
  try {
    if (parsed.action === "pause" || parsed.action === "unpause") return await runPauseAction(parsed.action, deps)
    // A pause is read here, before any new work: a start or a send is refused with the reason, nothing is sent.
    const pause = deps.pause ? await deps.pause.read() : NOT_PAUSED
    if (parsed.action === "attach") return await attach(parsed, deps)
    const blocked = refusalWhilePaused(parsed.action, pause)
    if (blocked !== undefined) {
      deps.err(blocked)
      return 1
    }
    if (parsed.action === "start") return await start(parsed, deps)
    const laterTurn = await laterTurnOf(parsed, deps)
    if (laterTurn === "refused") return 1
    const context: RunContext = {
      ...(laterTurn ? { laterTurn } : {}),
      client: deps.client,
      directory: deps.directory,
      settings: deps.settings,
      // Only the user at a terminal names a network level on the command line; without one a level can only narrow.
      policyFor: (requested) => Effect.succeed(policyOf([], parsed.mode, networkOf(deps.settings, requested, deps.isTerminal))),
      canAnswer: deps.isTerminal,
      pause,
      ...(deps.signal ? { signal: deps.signal } : {}),
    }
    if (parsed.action === "stdin") {
      await runStdin(context)
      return 0
    }
    if (parsed.action === "list" && parsed.agents) {
      const agents = await Actions.list(deps.client)
      deps.out(parsed.json ? JSON.stringify(agents) : renderAgents(agents))
      return 0
    }
    if (parsed.action === "list") return await listCommand(parsed, deps)
    // Usage is read here, not through the request core: it needs the job costs too, and it never reaches a model.
    if (parsed.action === "usage") {
      const word = parsed.args[0]
      const agent = word === undefined ? undefined : word === "auto" ? "auto" : AGENT_NAMES[word]
      const view = await readUsage(deps.client, agent, parsed.flags.fresh === true)
      deps.out(parsed.json ? JSON.stringify(view) : renderUsage(view, Date.now()))
      return 0
    }
    const checked = await Effect.runPromise(parseRequest(toRequest(parsed.action, parsed.args, parsed.flags)))
    const value = await Effect.runPromise(run(context, checked))
    deps.out(parsed.json ? JSON.stringify(value) : show(parsed.action, value))
    return 0
  } catch (error) {
    deps.err(error instanceof Error ? error.message : String(error))
    return 1
  }
}

/**
 * `--network` on send or resume. A job keeps the level it was started with: a stricter one applies as it is, a wider
 * one only after the user's yes at the terminal.
 */
async function laterTurnOf(parsed: ParsedJobs, deps: JobsDeps): Promise<RunContext["laterTurn"] | "refused"> {
  const network = parsed.flags.network as Network | undefined
  const job = parsed.args[0]
  if (network === undefined || job === undefined || (parsed.action !== "send" && parsed.action !== "resume")) return undefined
  const has = (await deps.client.call("job.get", { job })).network
  if (has === undefined || !widerNetwork(network, has)) return { network, widen: false }
  const question = `Job ${job} was started with network ${has}. Give it network ${network} from now on?`
  if (deps.isTerminal && (await deps.confirm?.(question))) return { network, widen: true }
  deps.err(`Nothing was sent: the job keeps network ${has}. A wider level needs your yes at a terminal.`)
  return "refused"
}

/**
 * `list` shows this project's jobs that have not ended and its newest finished ones. `list --all` shows every job of
 * every folder, printed page by page (oldest first), so a long history is never held at once.
 */
async function listCommand(parsed: ParsedJobs, deps: JobsDeps): Promise<number> {
  const print = (jobs: JobInfo[]) => deps.out(parsed.json ? JSON.stringify(jobs) : renderJobs(jobs))
  if (parsed.flags.all) {
    let printed = 0
    for await (const page of jobPages(deps.client, true, deps.signal, FINISHED_PAGE)) {
      if (page.length === 0 && printed > 0) break
      print(page)
      printed += page.length
    }
    return 0
  }
  const found = await listJobs(deps.client, { keep: (job) => inProject(job, deps.directory), signal: deps.signal })
  print(found.jobs)
  if (found.more && !parsed.json) deps.out("More finished jobs may be older: yukioshi jobs list --all")
  return 0
}

/** Only the user at a terminal starts work again: a script or an agent that could unpause would undo the user's pause. */
export function unpauseRefusal(isTerminal: boolean): string | undefined {
  return isTerminal ? undefined : "unpause needs a terminal: only you can start background agents again. Run `yukioshi jobs unpause` in your own terminal."
}

/**
 * `pause` and `unpause` change only the pause file. They open no backend (opening one would start it), so the command
 * calls this before it connects.
 */
export async function runPauseAction(
  action: "pause" | "unpause",
  deps: Pick<JobsDeps, "pause" | "isTerminal" | "out" | "err"> & { readonly queue?: (paused: boolean) => Promise<string | undefined> },
): Promise<number> {
  const refused = action === "unpause" ? unpauseRefusal(deps.isTerminal) : undefined
  if (refused !== undefined) {
    deps.err(refused)
    return 2
  }
  if (!deps.pause) {
    deps.err("Pausing is not available in this build.")
    return 1
  }
  // The backend's queue follows the pause. Unpause releases the backend first: if that fails, the pause file stays.
  if (action === "pause") await deps.pause.write(true)
  const note = deps.queue ? await deps.queue(action === "pause") : undefined
  if (action === "unpause") {
    if (note !== undefined) {
      deps.err(note)
      return 1
    }
    await deps.pause.write(false)
  }
  if (note !== undefined) deps.err(note)
  deps.out(action === "pause" ? pausedText() : "Background agents start new work again. Running jobs were not touched; see `yukioshi jobs list`.")
  return 0
}

/** What the user sees after a pause: what it stops and what it does not. */
function pausedText(): string {
  return "Background agents are paused: no new job starts and no message is sent to a running job. Jobs already running keep going, answers and stop still work, and the agent backend keeps running. Run `yukioshi jobs unpause` in your terminal to start again."
}

/** A start: the session choice (new, the last one, one named, or picked from the list), then core's spec. */
async function start(parsed: ParsedJobs, deps: JobsDeps): Promise<number> {
  const agent = parsed.flags.agent as AgentKind
  let choice: SessionChoice = "continue"
  if (parsed.session === "new") choice = "fresh"
  else if (parsed.session === "pick") {
    const listing = await deps.client.call("session.list", { agent, folder: deps.directory })
    // Nothing to pick from: say so at once instead of asking for a number from an empty list.
    if (listing.sessions.length === 0) {
      deps.err("No saved sessions in this folder. Run again with --new to start a fresh one.")
      return 2
    }
    if (!deps.isTerminal || !deps.choose) {
      deps.out(
        listing.sessions
          .map((session) => `${session.id}  ${session.title ?? ""}${session.possibly_in_use ? "  (may be open elsewhere)" : ""}`.trimEnd())
          .join("\n"),
      )
      deps.err("--pick needs a terminal. Pass the id of a session above with --session <id>, or use --new.")
      return 2
    }
    const picked = await deps.choose(listing)
    if (!picked) {
      deps.err("No session selected. Run again and enter a number from the list, or add --new to start a fresh conversation.")
      return 2
    }
    // A session that may be open in the user's own agent is not taken silently: a new session starts from it (fork),
    // and the user can take it over on the next run with --take.
    if (listing.sessions.some((session) => session.id === picked && session.possibly_in_use === true)) {
      deps.err(`Session ${picked} may be open elsewhere, so the job starts a new session from it. Add --session ${picked} --take to take it over instead.`)
      choice = { fork: picked }
    } else choice = { pick: picked }
  } else if (parsed.session !== undefined) {
    if (parsed.sessionMode === "fork") choice = { fork: parsed.session }
    else if (parsed.sessionMode === "take") choice = { take: parsed.session }
    else choice = { pick: parsed.session }
  }
  const checked = await Effect.runPromise(parseRequest(toRequest("start", parsed.args, parsed.flags)))
  if (checked.action !== "start") throw new Error("a start request was expected")
  const spec: JobSpec = {
    ...startSpec(checked, {
      cwd: deps.directory,
      policy: policyOf([], parsed.mode, networkOf(deps.settings, checked.network, deps.isTerminal)),
      settings: deps.settings,
    }),
    session: choice,
    ...(parsed.docker ? { isolation: "docker" as const } : {}),
  }
  const info = await Actions.start(deps.client, spec)
  deps.out(parsed.json ? JSON.stringify(info) : show("start", info))
  return 0
}

/** Follows one job and prints what the user is told about it, until it ends. */
async function attach(parsed: ParsedJobs, deps: JobsDeps): Promise<number> {
  const job = parsed.args[0]!
  const controller = new AbortController()
  const stop = () => controller.abort()
  deps.signal?.addEventListener("abort", stop, { once: true })
  try {
    const { ended } = await followJob({
      client: deps.client,
      job,
      after: 0,
      signal: controller.signal,
      notify: (notice) => deps.out(`${notice.title}: ${notice.message}`),
    })
    return ended ? 0 : 1
  } finally {
    deps.signal?.removeEventListener("abort", stop)
  }
}

/** The text of an answer: the job list, one job, or the brief the core gives for the other actions. */
export function show(action: Action, value: unknown): string {
  if (action === "list") return renderJobs(value as never)
  if (action === "status" || action === "answer" || action === "resume" || action === "start") return renderJob(value as never)
  if (action === "rename") return renderJob(value as never)
  if (action === "result") return renderResult(value as never)
  if (action === "plan") return renderPlan(value as never)
  if (action === "usage") return renderUsage(value as UsageView, Date.now())
  return briefAnswer(action as BriefAction, value as never)
}
