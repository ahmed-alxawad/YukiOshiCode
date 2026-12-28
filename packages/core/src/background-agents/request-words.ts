// The words of the background agents command, as one request. Pure: the yargs command lives in the cli package.
// The request is checked by parseRequest (request.ts), which refuses a field that the command does not own.

export const ACTIONS = [
  "list",
  "start",
  "send",
  "answer",
  "stop",
  "resume",
  "status",
  "result",
  "rename",
  "wait",
  "usage",
  "plan",
] as const

export type Action = (typeof ACTIONS)[number]

// Actions that answer for the user or start work the user did not ask for in this session.
export const MODEL_REFUSED: ReadonlySet<Action> = new Set(["start", "send", "answer", "resume", "rename"])

export interface Flags {
  readonly agent?: string
  readonly model?: string
  readonly title?: string
  readonly worktree?: boolean
  readonly seconds?: number
  readonly mode?: string
  readonly network?: string
  readonly scope?: string
  readonly option?: string
  readonly text?: string
  readonly fresh?: boolean
  readonly all?: boolean
}

/** Turns the words on the command line into one request. The schema then checks it. */
export function toRequest(action: Action, args: readonly string[], flags: Flags): unknown {
  const [first = "", second = ""] = args
  const rest = args.slice(1).join(" ")
  switch (action) {
    case "list":
      return { action, all: flags.all }
    case "start":
      return {
        action,
        prompt: args.join(" "),
        agent: flags.agent,
        model: flags.model,
        title: flags.title,
        worktree: flags.worktree,
        network: flags.network,
      }
    case "send":
      return { action, job: first, text: rest, mode: flags.mode }
    case "answer":
      return { action, job: first, request: second, decision: args[2], scope: flags.scope, option: flags.option, text: flags.text }
    case "stop":
    case "status":
    case "result":
      return { action, job: first }
    case "rename":
      return { action, job: first, title: rest }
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
