import { Effect, Schedule } from "effect"
import { rm, rename as renamePromise } from "node:fs/promises"

/**
 * Atomic replace: the caller has written `temporary` beside `target`, and this moves it over `target`.
 *
 * Windows (and some antivirus or sync tools) refuse a rename onto a file another process has open, for a moment.
 * Only those transient codes are retried, for about a second in total. Any other error fails at once. On final
 * failure the temporary file is removed, and the original error is what the caller sees.
 */
export const RETRY_CODES: ReadonlySet<string> = new Set(["EPERM", "EACCES", "EBUSY"])
export const RETRY_WINDOW_MS = 1000
export const RETRY_INTERVAL_MS = 10

/** The errno code of a Node error, or of the Node error inside an Effect PlatformError (`reason.cause`). */
export function errorCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined
  if ("code" in error && typeof error.code === "string") return error.code
  if ("reason" in error && typeof error.reason === "object" && error.reason !== null && "cause" in error.reason)
    return errorCode(error.reason.cause)
  if ("cause" in error) return errorCode(error.cause)
  return undefined
}

export function isRetryableRename(error: unknown): boolean {
  const code = errorCode(error)
  return code !== undefined && RETRY_CODES.has(code)
}

export interface ReplaceOps {
  readonly rename?: (from: string, to: string) => Promise<void>
  readonly remove?: (path: string) => Promise<void>
  readonly sleep?: (ms: number) => Promise<void>
}

/** Promise form, for callers that use node:fs/promises. */
export async function replaceFile(temporary: string, target: string, ops: ReplaceOps = {}): Promise<void> {
  const rename = ops.rename ?? renamePromise
  const remove = ops.remove ?? ((path: string) => rm(path, { force: true }))
  const sleep = ops.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)))
  const deadline = Date.now() + RETRY_WINDOW_MS
  for (;;) {
    try {
      await rename(temporary, target)
      return
    } catch (error) {
      if (!isRetryableRename(error) || Date.now() >= deadline) {
        await remove(temporary).catch(() => undefined)
        throw error
      }
      await sleep(RETRY_INTERVAL_MS)
    }
  }
}

export interface ReplaceEffectOps<E> {
  readonly rename: (from: string, to: string) => Effect.Effect<void, E>
  readonly remove: (path: string) => Effect.Effect<void, unknown>
}

/** Effect form, for callers that rename through the Effect FileSystem service. */
export function replaceFileEffect<E>(
  temporary: string,
  target: string,
  ops: ReplaceEffectOps<E>,
): Effect.Effect<void, E> {
  return Effect.suspend(() => {
    const deadline = Date.now() + RETRY_WINDOW_MS
    return ops.rename(temporary, target).pipe(
      Effect.retry({
        while: (error: E) => isRetryableRename(error) && Date.now() < deadline,
        schedule: Schedule.spaced(`${RETRY_INTERVAL_MS} millis`),
      }),
      Effect.onError(() => ops.remove(temporary).pipe(Effect.ignore)),
    )
  })
}
