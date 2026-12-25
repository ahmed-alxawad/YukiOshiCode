import { Effect } from "effect"
import type { Argv } from "yargs"
import type { AgentInfo, JobInfo, JobResult, Plan, UsageReport } from "@yukioshi/agents"
import { Agent } from "@/agent/agent"
import { Config } from "@/config/config"
import { InstanceState } from "@/effect/instance-state"
import { CliError, effectCmd, fail } from "../cli/effect-cmd"
import { openClient } from "./client"
import * as Format from "./format"
import { policyFor } from "./policy"
import { run, type RunContext } from "./run"
import { parseRequest } from "./request"
import { parseSettings } from "./settings"
import { runStdin } from "./stdin"
import { serviceCommand } from "./service-command"

export const ACTIONS = [
  "list",
  "start",
  "send",
  "answer",
  "stop",
  "resume",
  "status",
  "result",
  "wait",
  "usage",
  "plan",
] as const

type Action = (typeof ACTIONS)[number]

// Actions that answer for the user or start work the user did not ask for in this session.
const MODEL_REFUSED: ReadonlySet<Action> = new Set(["start", "send", "answer", "resume"])

interface Flags {
  readonly agent?: string
  readonly model?: string
  readonly title?: string
  readonly worktree?: boolean
  readonly seconds?: number
  readonly mode?: string
  readonly scope?: string
  readonly option?: string
  readonly text?: string
  readonly fresh?: boolean
}

/** Turns the words on the command line into one request. The schema then checks it. */
export function toRequest(action: Action, args: readonly string[], flags: Flags): unknown {
  const [first = "", second = ""] = args
  const rest = args.slice(1).join(" ")
  switch (action) {
    case "list":
      return { action }
    case "start":
      return { action, prompt: args.join(" "), agent: flags.agent, model: flags.model, title: flags.title, worktree: flags.worktree }
    case "send":
      return { action, job: first, text: rest, mode: flags.mode }
    case "answer":
      return { action, job: first, request: second, decision: args[2], scope: flags.scope, option: flags.option, text: flags.text }
    case "stop":
    case "status":
    case "result":
      return { action, job: first }
    case "resume":
      return { action, job: first, text: rest || undefined }
    case "wait":
      return { action, jobs: [...args], seconds: flags.seconds }
    case "usage":
      return { action, agent: first || undefined, fresh: flags.fresh }
    case "plan":
      return { action, agent: flags.agent, model: flags.model, prompt: args.join(" ") || undefined }
  }
}

export const AgentsCommand = effectCmd({
  command: "agents [action] [args..]",
  describe: "start, message, wait for and stop coding agents that work in the background",
  builder: (yargs: Argv) =>
    yargs
      .positional("action", {
        describe: `one of: ${ACTIONS.join(", ")}`,
        type: "string",
      })
      .positional("args", { describe: "job ids, prompts or answers, depending on the action", type: "string", array: true })
      .option("json", { describe: "print the answer as JSON", type: "boolean", default: false })
      .option("stdin", { describe: "read one JSON request per line and answer each with a JSON line", type: "boolean", default: false })
      .option("agent", { describe: "claude, codex, antigravity, opencode or auto", type: "string" })
      .option("model", { describe: "model for the job", type: "string" })
      .option("title", { describe: "short title of the job", type: "string" })
      .option("worktree", { describe: "give the job a git worktree of its own", type: "boolean" })
      .option("seconds", { describe: "how long wait may take, at most 600", type: "number" })
      .option("mode", { describe: "send: steer or queue", type: "string" })
      .option("scope", { describe: "answer: once or session", type: "string" })
      .option("option", { describe: "answer: the id of the chosen option", type: "string" })
      .option("text", { describe: "answer: the text of a reply", type: "string" })
      .option("fresh", { describe: "usage: read the quota again instead of using the last reading", type: "boolean" })
      .option("yes", { describe: "service install or remove: do it without a second question", type: "boolean", default: false })
      .example("$0 agents start \"fix the failing test\" --agent claude", "start a job on Claude Code")
      .example("$0 agents wait job-1 --seconds 120", "wait until a job needs an answer or ends")
      .example("$0 agents --stdin", "read JSON requests from stdin"),
  handler: Effect.fn("Cli.agents")(function* (args) {
    if (args.action === "service") return yield* serviceCommand(args.args ?? [], args.yes)
    if (process.env.YUKIOSHI_MODEL_SHELL === "1" && (args.stdin || MODEL_REFUSED.has(args.action as Action))) {
      return yield* fail("Agent jobs cannot be started, messaged, answered or resumed from a model shell. Ask the user to run it.")
    }
    const cfg = yield* Config.use.get()
    const settings = parseSettings(cfg.agents)
    if (!settings.ok) return yield* fail(settings.message)
    if (!settings.value.enabled) return yield* fail("The agents are turned off. Set agents.enabled to true to use them.")

    const agent = yield* Agent.Service
    const directory = yield* InstanceState.directory
    return yield* Effect.acquireUseRelease(
      connect(settings.value.keepRunning),
      (client) => {
        const context: RunContext = { client, directory, settings: settings.value, policyFor: () => cliPolicy(agent) }
        return args.stdin ? Effect.promise(() => runStdin(context)) : runAction(context, args)
      },
      (client) => Effect.promise(() => client.close()).pipe(Effect.ignore),
    )
  }),
})

// The command is typed by the user, so a new job gets the rules of the default agent. A person is
// there to answer its asks, so the mode is the default one.
function cliPolicy(agent: Agent.Interface) {
  return Effect.gen(function* () {
    const info = yield* agent.get(yield* agent.defaultAgent())
    return policyFor(info.permission, "manual")
  }).pipe(Effect.mapError((error) => new Error(String(error))))
}

function connect(keepRunning: boolean) {
  return Effect.tryPromise({
    try: () => openClient({ keepRunning }),
    catch: (error) => new CliError({ message: `Could not reach the agent backend: ${error instanceof Error ? error.message : String(error)}` }),
  })
}

function runAction(context: RunContext, args: { readonly action?: string; readonly args?: readonly (string | number)[]; readonly json: boolean } & Flags) {
  return Effect.gen(function* () {
    const action = args.action as Action | undefined
    if (!action || !ACTIONS.includes(action)) return yield* fail(`Name one action: ${ACTIONS.join(", ")}.`)
    const request = yield* parseRequest(toRequest(action, (args.args ?? []).map(String), args)).pipe(
      Effect.catch((error) => fail(error.message)),
    )
    const result = yield* run(context, request).pipe(Effect.catch((error) => fail(error.message)))
    process.stdout.write(`${args.json ? JSON.stringify(result, null, 2) : render(request.action, result)}\n`)
  })
}

function render(action: string, result: unknown): string {
  switch (action) {
    case "list":
      return Format.renderAgents(result as AgentInfo[])
    case "usage":
      return Format.renderUsage(result as UsageReport[])
    case "plan":
      return Format.renderPlan(result as Plan)
    case "wait":
      return Format.renderJobs(result as JobInfo[])
    case "result":
      return Format.renderResult(result as JobResult)
    default:
      return Format.renderJob(result as JobInfo)
  }
}
