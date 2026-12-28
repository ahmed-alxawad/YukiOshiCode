import { parseSlashHead } from "./parse"

// "/a && /b" runs the slash commands one after another, in the order typed. Every part must
// name a known command, and a command without arguments takes none; otherwise the text stays
// an ordinary prompt, so nothing is dropped or run by surprise.
export const SLASH_CHAIN_SEPARATOR = " && "

export type SlashChainCommand = {
  slash?: { name: string; aliases?: readonly string[]; arguments?: boolean }
  run: (input?: string) => unknown
}

export function slashChain<T extends SlashChainCommand>(text: string, commands: readonly T[]) {
  const parts = text.split(SLASH_CHAIN_SEPARATOR)
  if (parts.length < 2) return
  const steps: { command: T; input: string }[] = []
  for (const part of parts) {
    const head = parseSlashHead(part.trim(), /\s/)
    if (!head) return
    const command = commands.find(
      (command) => command.slash?.name === head.name || command.slash?.aliases?.includes(head.name) === true,
    )
    if (!command) return
    const takesArguments = command.slash?.arguments === true
    if (!takesArguments && head.arguments.trim() !== "") return
    steps.push({ command, input: takesArguments ? head.arguments : "" })
  }
  return steps
}

/**
 * "/copy" or "/copy N" typed where no session is open: the command does not exist there, and the text must not go
 * to the model as a prompt.
 */
export function needsSession(text: string, sessionID: string | undefined) {
  return sessionID === undefined && /^\/copy(\s+\d+)?\s*$/.test(text)
}

// Only these may be followed by another command: they act at once, open no question and report a failure by
// returning false. Any other command may only be last, so nothing runs behind a question or a failed step.
const MAY_BE_FOLLOWED: ReadonlySet<string> = new Set(["color", "raw", "todo"])

/** The first command that cannot be followed by another one, or undefined when the chain may run. */
export function chainRefusal(steps: readonly { command: SlashChainCommand }[]) {
  return steps.slice(0, -1).find((step) => !MAY_BE_FOLLOWED.has(step.command.slash?.name ?? ""))?.command.slash?.name
}

/**
 * Runs the steps in order. The rest is not run when a step fails (throws or returns false) or leaves a question
 * open. Returns how many steps were not run.
 */
export async function runSlashChain(
  steps: readonly { command: SlashChainCommand; input: string }[],
  questionOpen: () => boolean,
) {
  for (const [index, step] of steps.entries()) {
    const left = steps.length - index - 1
    const result = await Promise.resolve()
      .then(() => step.command.run(step.input))
      .catch(() => false)
    if (result === false) return left
    if (left > 0 && questionOpen()) return left
  }
  return 0
}
