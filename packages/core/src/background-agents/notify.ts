import type { AgentsClient, Event } from "@yukioshi/agents"
import { openClient, type BackendSettings, type OpenOptions } from "./client.js"
import { plain } from "./format.js"

export interface Notice {
  readonly title: string
  readonly message: string
  readonly variant: "info" | "warning"
}

const RETRY_MS = 2_000
const MAX_FAILURES = 5

/** What the user is told about one event of a job, or nothing when the event is routine. */
export function noticeFor(job: string, event: Event): Notice | undefined {
  if (event.type === "request") {
    return {
      title: "Agent needs an answer",
      message: `Job ${job}: ${plain(event.title)}. Answer with: yukioshi agents answer ${job} ${plain(event.id)} allow|deny|reply`,
      variant: "warning",
    }
  }
  // The backend's notices (a host the sandbox refused, for one). The text comes from the agent: it is made plain first.
  if (event.type === "notice") {
    return { title: "Agent job notice", message: `Job ${job}: ${plain(event.text)}`, variant: event.level === "info" ? "info" : "warning" }
  }
  if (event.type === "state" && event.state === "idle") {
    return {
      title: "Agent finished its turn",
      message: `Job ${job} waits for your next message. See the result with: yukioshi agents result ${job}`,
      variant: "info",
    }
  }
  if (event.type === "state" && isFinal(event.state)) {
    return {
      title: "Agent job ended",
      message: `Job ${job} ${event.state}. See it with: yukioshi agents result ${job}`,
      variant: event.state === "done" ? "info" : "warning",
    }
  }
  return undefined
}

function isFinal(state: string) {
  return state === "done" || state === "failed" || state === "stopped"
}

/**
 * Follows one job from `after` until it ends. Returns the number of the last event it saw, and whether
 * the job ended. The stream may stop early when the backend restarts, so the caller asks again.
 */
export async function followJob(options: {
  readonly client: AgentsClient
  readonly job: string
  readonly after: number
  readonly signal: AbortSignal
  readonly notify: (notice: Notice) => void
}): Promise<{ readonly after: number; readonly ended: boolean }> {
  let after = options.after
  const events = options.client.events({ after, jobs: [options.job], signal: options.signal })
  for await (const event of events) {
    after = Math.max(after, event.seq)
    const notice = noticeFor(options.job, event)
    if (notice) options.notify(notice)
    if (event.type === "state" && isFinal(event.state)) return { after, ended: true }
  }
  return { after, ended: false }
}

/**
 * Follows a job in the background until it ends, with a connection of its own. A lost connection is
 * opened again from the last event seen; after several failures in a row, `onError` gets the last one.
 */
export function followInBackground(options: {
  readonly job: string
  readonly after: number
  readonly backend: BackendSettings
  readonly open: Pick<OpenOptions, "dataDir" | "embedded" | "connect">
  readonly notify: (notice: Notice) => void
  readonly onError: (error: unknown) => void
}): AbortController {
  const controller = new AbortController()
  void follow({ ...options, signal: controller.signal })
  return controller
}

async function follow(options: {
  readonly job: string
  readonly after: number
  readonly backend: BackendSettings
  readonly open: Pick<OpenOptions, "dataDir" | "embedded" | "connect">
  readonly signal: AbortSignal
  readonly notify: (notice: Notice) => void
  readonly onError: (error: unknown) => void
}): Promise<void> {
  let after = options.after
  let failures = 0
  while (!options.signal.aborted) {
    try {
      const client = await openClient({ ...options.open, signal: options.signal, backend: options.backend })
      const progress = await followJob({ ...options, client, after }).finally(() => client.close())
      after = progress.after
      if (progress.ended) return
      failures = 0
      await sleep(RETRY_MS, options.signal)
    } catch (error) {
      if (options.signal.aborted) return
      failures += 1
      if (failures >= MAX_FAILURES) return options.onError(error)
      await sleep(RETRY_MS, options.signal)
    }
  }
}

function sleep(ms: number, signal: AbortSignal) {
  return new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms)
    signal.addEventListener("abort", () => {
      clearTimeout(timer)
      resolve()
    }, { once: true })
  })
}
