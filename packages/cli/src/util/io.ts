import { fstatSync } from "node:fs"
import { text } from "node:stream/consumers"

export async function readStdin(signal?: AbortSignal) {
  if (!signal) return text(process.stdin)
  if (signal.aborted) {
    process.stdin.destroy()
    return ""
  }
  const abort = () => {
    process.stdin.destroy()
  }
  signal.addEventListener("abort", abort, { once: true })
  return text(process.stdin)
    .catch((error) => {
      if (signal.aborted) return ""
      throw error
    })
    .finally(() => {
      signal.removeEventListener("abort", abort)
    })
}

/**
 * Reads a shell pipe or redirected file in full, however slow its producer. Any other stdin (the socket
 * that spawn's default stdio gives a child) is read only if its first data or its end arrives within
 * `grace` milliseconds; otherwise it is closed unread.
 */
export async function readStdinIfReady(grace: number, signal?: AbortSignal) {
  if (signal?.aborted) {
    process.stdin.destroy()
    return undefined
  }
  const stat = fstatSync(0)
  if (stat.isFIFO() || stat.isFile()) {
    const value = await readStdin(signal)
    return signal?.aborted ? undefined : value
  }
  return readSocketWithin(grace, signal)
}

// Reads through Bun's stream reader. A 'readable' listener here loses the stream's end: text() then fails
// with "Premature close" once data has arrived.
async function readSocketWithin(grace: number, signal?: AbortSignal) {
  const reader = Bun.stdin.stream().getReader()
  let timer: ReturnType<typeof setTimeout> | undefined
  const first = await Promise.race([
    reader.read(),
    new Promise<"timeout">((resolve) => {
      timer = setTimeout(() => resolve("timeout"), grace)
    }),
  ]).finally(() => clearTimeout(timer))
  if (first === "timeout" || signal?.aborted) {
    await reader.cancel()
    return undefined
  }
  const decoder = new TextDecoder()
  let text = ""
  let next = first
  while (!next.done) {
    text += decoder.decode(next.value, { stream: true })
    next = await reader.read()
  }
  return text + decoder.decode()
}
