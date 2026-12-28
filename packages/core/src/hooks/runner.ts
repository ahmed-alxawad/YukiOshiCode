export * as HooksRunner from "./runner.js"

import type { ConfigHooks } from "@yukioshi/schema/config/hooks"
import { childEnvironment } from "@yukioshi/util/child-env"
import { AppProcess } from "@yukioshi/util/process"
import { ChildProcess } from "effect/process"
import { Effect, Option } from "effect"
import { Redact } from "../redact.js"
import * as ShellSelect from "../shell/select.js"
import * as HttpHook from "./http.js"

export type EventName =
  | "PreToolUse"
  | "PostToolUse"
  | "UserPromptSubmit"
  | "SessionStart"
  | "Stop"
  | "SubagentStart"
  | "SubagentStop"
  | "PreCompact"
  | "Notification"

export const CONFIG_KEYS = {
  PreToolUse: "preToolUse",
  PostToolUse: "postToolUse",
  UserPromptSubmit: "userPromptSubmit",
  SessionStart: "sessionStart",
  Stop: "stop",
  SubagentStart: "subagentStart",
  SubagentStop: "subagentStop",
  PreCompact: "preCompact",
  Notification: "notification",
} as const satisfies Record<EventName, keyof ConfigHooks.Info>

/** The hooks that apply, per event. Built from the accepted config documents, global first. */
export type HookSet = { readonly [Event in EventName]?: readonly ConfigHooks.Hook[] }

export interface Result {
  /** A hook blocked: the reason to show, or to send to the model. */
  readonly blocked?: string
  /** Stdout of successful UserPromptSubmit / SessionStart hooks, added as context. */
  readonly context: readonly string[]
  /** Text that replaces the completed tool call's output, from a PostToolUse hook's updatedToolOutput. */
  readonly replaced?: string
  /** Hooks that failed without blocking (other exit codes, timeouts, launch errors). Already written to the log. */
  readonly warnings: readonly string[]
  readonly ran: number
}

export interface RunInput {
  readonly hooks: HookSet
  readonly event: EventName
  readonly payload: Record<string, unknown>
  readonly cwd: string
  readonly toolName?: string
  readonly signal?: AbortSignal
}

const MAX_OUTPUT = 16_000
const COMMAND_TIMEOUT_MS = 60_000
// Model/provider API keys and other credentials in the environment are never passed to hook commands.
const HIDDEN_ENV_PATTERN =
  /(_API_KEY|_TOKEN|_SECRET|_SECRET_KEY|_SECRET_ACCESS_KEY|_ACCESS_KEY|_PRIVATE_KEY|_PASSWORD|_PASSWD)$|^(PASSWORD|PASSWD|DATABASE_URL)$/i

/** Compiles a matcher; undefined when it is not a valid regular expression. Case-insensitive, like Claude Code's. */
export function compile(matcher: string): RegExp | undefined {
  try {
    return new RegExp(`^(?:${matcher})$`, "i")
  } catch {
    return undefined
  }
}

/**
 * Whether the hook applies to this tool. An invalid matcher fails closed for PreToolUse (the hook guards every call)
 * and skips the hook for other events.
 */
export function matches(event: EventName, hook: ConfigHooks.Hook, toolName: string | undefined): boolean {
  const matcher = hook.matcher
  if (!matcher || matcher === "*" || toolName === undefined) return true
  const regex = compile(matcher)
  if (regex) return regex.test(toolName)
  return event === "PreToolUse"
}

/** Whether any hook (command or HTTP) is configured for the event. */
export function has(hooks: HookSet | undefined, event: EventName): boolean {
  return (hooks?.[event]?.length ?? 0) > 0
}

// Matchers already reported, so a broken matcher warns once per hook and not on every call.
const warnedMatchers = new Set<string>()

interface Decision {
  decision?: string
  reason?: string
  additionalContext?: string
  updatedToolOutput?: string
}

/** Claude Code style JSON output: {"decision":"block","reason":"..."} or {"additionalContext":"..."}. */
export function parseDecision(stdout: string): Decision | undefined {
  if (!stdout.startsWith("{")) return undefined
  try {
    const parsed = JSON.parse(stdout) as Record<string, unknown>
    const nested = (parsed.hookSpecificOutput ?? {}) as Record<string, unknown>
    const decision =
      typeof parsed.decision === "string" ? parsed.decision : nested.permissionDecision === "deny" ? "block" : undefined
    const reason =
      typeof parsed.reason === "string"
        ? parsed.reason
        : typeof nested.permissionDecisionReason === "string"
          ? nested.permissionDecisionReason
          : undefined
    const additionalContext =
      typeof nested.additionalContext === "string"
        ? nested.additionalContext
        : typeof parsed.additionalContext === "string"
          ? parsed.additionalContext
          : undefined
    const updatedToolOutput = typeof nested.updatedToolOutput === "string" ? nested.updatedToolOutput : undefined
    return {
      ...(decision ? { decision } : {}),
      ...(reason ? { reason } : {}),
      ...(additionalContext ? { additionalContext } : {}),
      ...(updatedToolOutput !== undefined ? { updatedToolOutput } : {}),
    }
  } catch {
    return undefined
  }
}

/**
 * Output that starts like a JSON object but does not parse. Plain text is not garbage: Claude Code treats it as
 * a message, and a hook that prints it is allowed.
 */
export function isGarbage(stdout: string): boolean {
  return stdout.startsWith("{") && parseDecision(stdout) === undefined
}

/** What a successful hook's output means: a block, context or replaced tool output, or nothing. */
export function decide(event: EventName, stdout: string): { blocked?: string; context?: string; replaced?: string } {
  const decision = parseDecision(stdout)
  if (decision?.decision === "block") return { blocked: decision.reason || `Blocked by a ${event} hook.` }
  if (event === "PostToolUse" && decision?.updatedToolOutput !== undefined)
    return { replaced: decision.updatedToolOutput }
  if (decision?.additionalContext) return { context: decision.additionalContext }
  if (stdout && !decision && (event === "UserPromptSubmit" || event === "SessionStart")) return { context: stdout }
  return {}
}

export function hiddenEnv(): Record<string, string> {
  const hidden: Record<string, string> = {}
  for (const key of Object.keys(process.env)) {
    if (HIDDEN_ENV_PATTERN.test(key)) hidden[key] = ""
  }
  return hidden
}

type Outcome =
  | { readonly kind: "exit"; readonly code: number; readonly stdout: string; readonly stderr: string }
  | { readonly kind: "timeout" }
  | { readonly kind: "error" }

const spawnCommand = Effect.fn("HooksRunner.spawnCommand")(function* (input: {
  readonly command: string
  readonly shell: string
  readonly cwd: string
  readonly event: EventName
  readonly stdin: string
  readonly timeoutMs: number
  readonly signal?: AbortSignal
}) {
  const processes = yield* AppProcess.Service
  // PowerShell gets the same arguments as in the shell tool (no profile, no prompts); other shells take the plain line.
  const powershell = ShellSelect.ps(input.shell)
  const [file, args] = powershell
    ? [input.shell, ShellSelect.args(input.shell, `${input.command}; if ($LASTEXITCODE) { exit $LASTEXITCODE }`)]
    : [input.command, []]
  return yield* processes
    .run(
      ChildProcess.make(file, args, {
        shell: powershell ? false : input.shell,
        cwd: input.cwd,
        env: childEnvironment({
          extra: { ...hiddenEnv(), YUKIOSHI_PROJECT_DIR: input.cwd, YUKIOSHI_HOOK_EVENT: input.event },
        }),
        extendEnv: false,
      }),
      { stdin: input.stdin, maxOutputBytes: MAX_OUTPUT, maxErrorBytes: MAX_OUTPUT, signal: input.signal },
    )
    .pipe(
      Effect.timeoutOption(input.timeoutMs),
      Effect.map((result): Outcome => {
        if (Option.isNone(result)) return { kind: "timeout" }
        return {
          kind: "exit",
          code: result.value.exitCode,
          stdout: result.value.stdout.toString("utf8"),
          stderr: result.value.stderr.toString("utf8"),
        }
      }),
      Effect.catchCause(() => Effect.succeed<Outcome>({ kind: "error" })),
    )
})

/**
 * Runs the hooks of one event in order. A block stops the list. A hook that cannot give an answer warns and the call
 * goes on, unless the hook fails closed (see `failsClosed`). Output is masked before it reaches the model or screen.
 */
export const run = Effect.fn("HooksRunner.run")(function* (input: RunInput) {
  if (!has(input.hooks, input.event)) return { context: [], warnings: [], ran: 0 } satisfies Result
  for (const hook of input.hooks[input.event] ?? []) {
    if (!hook.matcher || hook.matcher === "*" || compile(hook.matcher)) continue
    const key = `${input.event} ${JSON.stringify(hook)}`
    if (warnedMatchers.has(key)) continue
    warnedMatchers.add(key)
    yield* Effect.logWarning(
      `${input.event} hook matcher "${hook.matcher}" is not a valid regular expression; ${input.event === "PreToolUse" ? "the hook runs for every tool (fails closed)" : "the hook is skipped"}`,
    )
  }
  const shell = yield* ShellSelect.Service
  const hooks = (input.hooks[input.event] ?? []).filter((hook) => matches(input.event, hook, input.toolName))
  if (hooks.length === 0) return { context: [], warnings: [], ran: 0 } satisfies Result

  const resolvedShell = yield* shell.resolve({ priority: "compat" })
  // The payload carries the prompt and tool input/output; credentials in it are masked.
  const stdin = JSON.stringify(Redact.maskDeep({ hook_event_name: input.event, cwd: input.cwd, ...input.payload }))
  const context: string[] = []
  const warnings: string[] = []
  let blocked: string | undefined

  // Only a PreToolUse or UserPromptSubmit hook that sets failClosed blocks when it fails; the rest warn.
  const failsClosed = (hook: ConfigHooks.Hook) =>
    (input.event === "PreToolUse" || input.event === "UserPromptSubmit") && hook.failClosed === true

  // One short line: which hook, so the user can find it in the settings.
  const named = (command: string) => {
    const first = command.split("\n")[0]!
    return `${input.event} hook "${first.length > 60 ? `${first.slice(0, 57)}...` : first}"`
  }

  // Returns true when the list must stop.
  let replaced: string | undefined
  const failed = (hook: ConfigHooks.Hook, message: string) => {
    if (!failsClosed(hook)) {
      warnings.push(message)
      return false
    }
    blocked = `${message}; the hook has failClosed set, so it blocks.`
    return true
  }

  for (const hook of hooks) {
    if (HttpHook.isHook(hook)) {
      const target = `${input.event} HTTP hook to ${HttpHook.describe(hook.url)}`
      // Private destinations need the global config's opt-in: the source filter clears this flag for project hooks.
      const sent = yield* Effect.promise(() =>
        HttpHook.post({ hook, body: stdin, allowPrivate: hook.allowPrivateAddress === true, signal: input.signal }),
      )
      if (sent.kind === "abort") break
      if (sent.kind === "timeout") {
        if (failed(hook, `${target} timed out`)) break
        continue
      }
      if (sent.kind === "error") {
        if (failed(hook, `${target} failed: ${sent.message}`)) break
        continue
      }
      const body = sent.body.trim().slice(0, MAX_OUTPUT)
      if (input.event === "PreToolUse" && isGarbage(body)) {
        if (failed(hook, `${target} returned a body that is not valid JSON`)) break
        continue
      }
      const verdict = decide(input.event, body)
      if (verdict.blocked !== undefined) {
        blocked = verdict.blocked
        break
      }
      if (verdict.replaced !== undefined) replaced = verdict.replaced
      if (verdict.context) context.push(verdict.context)
      continue
    }

    if (input.signal?.aborted) break
    const outcome = yield* spawnCommand({
      command: hook.command,
      shell: resolvedShell,
      cwd: input.cwd,
      event: input.event,
      stdin,
      timeoutMs: hook.timeoutMs ?? COMMAND_TIMEOUT_MS,
      signal: input.signal,
    })
    yield* Effect.logDebug("hook command ended", {
      event: input.event,
      shell: resolvedShell,
      ...(outcome.kind === "exit"
        ? { code: outcome.code, stdoutBytes: outcome.stdout.length, stderrBytes: outcome.stderr.length }
        : { result: outcome.kind }),
    })
    if (outcome.kind === "error") {
      if (failed(hook, `${named(hook.command)} could not start`)) break
      continue
    }
    if (outcome.kind === "timeout") {
      if (failed(hook, `${named(hook.command)} timed out`)) break
      continue
    }
    const stdout = outcome.stdout.trim().slice(0, MAX_OUTPUT)
    const stderr = outcome.stderr.trim().slice(0, MAX_OUTPUT)
    if (outcome.code === 2) {
      blocked = stderr || stdout || `Blocked by a ${input.event} hook.`
      break
    }
    if (outcome.code !== 0) {
      const why = stderr.split("\n")[0]!.slice(0, 120)
      if (failed(hook, `${named(hook.command)} exited with code ${outcome.code}${why ? `: ${why}` : ""}`)) break
      continue
    }
    if (input.event === "PreToolUse" && isGarbage(stdout)) {
      if (failed(hook, `${named(hook.command)} printed output that is not valid JSON`)) break
      continue
    }
    const verdict = decide(input.event, stdout)
    if (verdict.blocked !== undefined) {
      blocked = verdict.blocked
      break
    }
    if (verdict.replaced !== undefined) replaced = verdict.replaced
    if (verdict.context) context.push(verdict.context)
  }

  const safe = (text: string) => Redact.scrubKnown(Redact.mask(text))
  const shown = warnings.map(safe)
  yield* Effect.forEach(shown, (warning) => Effect.logWarning(warning), { discard: true })
  return {
    ...(blocked ? { blocked: safe(blocked) } : {}),
    context: context.map(safe),
    warnings: shown,
    ...(replaced !== undefined ? { replaced: safe(replaced) } : {}),
    ran: hooks.length,
  } satisfies Result
})
