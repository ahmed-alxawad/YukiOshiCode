import { cancel, isCancel, log, outro } from "@clack/prompts"
import { Effect } from "effect"
import { errorMessage } from "../util/error"

const cancelled = Symbol("cancelled")

export function prompt<A>(run: (signal: AbortSignal) => Promise<A | symbol>) {
  return Effect.tryPromise({ try: run, catch: (cause) => cause }).pipe(
    Effect.flatMap((value) => (isCancel(value) ? Effect.fail(cancelled) : Effect.succeed(value))),
  )
}

export function requireInteractive(message: string) {
  if (process.stdin.isTTY && process.stdout.isTTY) return Effect.void
  return Effect.fail(new Error(message))
}

/**
 * Why a full-screen interface cannot start here, or undefined when it can. The interface draws with escape codes
 * and waits for keys, so it needs a terminal on stdin and stdout; `stdin: false` (mini) only needs stdout, because
 * mini reads piped stdin as context. The message has no escape codes, so it is safe to write to a file or a pipe.
 */
export function interactiveProblem(input: { readonly command: string; readonly stdin: boolean }) {
  const ready = input.stdin ? Boolean(process.stdin.isTTY && process.stdout.isTTY) : Boolean(process.stdout.isTTY)
  if (ready) return undefined
  return `${input.command} needs an interactive terminal${input.stdin ? " on stdin and stdout" : " on stdout"}. For scripts, use \`yukioshi run "<prompt>"\` instead.`
}

export const openUrl = Effect.fn("cli.prompt.open-url")(function* (url: string) {
  const browser = yield* Effect.promise(() => import("@yukioshi/util/open"))
  // Best effort: headless environments may lack a browser opener, and the caller already printed the URL.
  yield* Effect.tryPromise(() => browser.openUrl(url)).pipe(Effect.ignore)
})

export function handlePromptErrors<A, E, R>(effect: Effect.Effect<A, E, R>) {
  return effect.pipe(
    Effect.onInterrupt(() => Effect.sync(() => cancel("Cancelled"))),
    Effect.catchIf(
      (error) => error === cancelled,
      () =>
        Effect.sync(() => {
          cancel("Cancelled")
          process.exitCode = 130
        }),
    ),
    Effect.catch((error) =>
      Effect.sync(() => {
        log.error(errorMessage(error))
        outro("Failed")
        process.exitCode = 1
      }),
    ),
  )
}
