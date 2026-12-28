import { AgentsError } from "./errors"

export function throwIfAborted(signal: AbortSignal | undefined, action: string): void {
  if (signal?.aborted) throw new AgentsError("aborted", `${action} was cancelled.`)
}

/** Waits, but ends early with an `aborted` error when the signal fires. */
export function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new AgentsError("aborted", "The wait was cancelled."))
      return
    }
    const onAbort = () => {
      clearTimeout(timer)
      reject(new AgentsError("aborted", "The wait was cancelled."))
    }
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort)
      resolve()
    }, ms)
    signal?.addEventListener("abort", onAbort, { once: true })
  })
}
