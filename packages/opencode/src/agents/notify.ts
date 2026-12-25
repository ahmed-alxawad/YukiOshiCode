import type { AgentsClient, Event } from "@yukioshi/agents"
import { openClient } from "./client"

export interface Notice {
  readonly title: string
  readonly message: string
  readonly variant: "info" | "warning"
}

/** What the user is told about one event of a job, or nothing when the event is routine. */
export function noticeFor(job: string, event: Event): Notice | undefined {
  if (event.type === "request") {
    return {
      title: "Agent needs an answer",
      message: `Job ${job}: ${event.title}. Answer with: yukioshi agents answer ${job} ${event.id} allow|deny|reply`,
      variant: "warning",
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

/** Follows one job until it ends, telling the user about each notice. Ends when the signal aborts. */
export async function followJob(options: {
  readonly client: AgentsClient
  readonly job: string
  readonly after: number
  readonly signal: AbortSignal
  readonly notify: (notice: Notice) => void
}): Promise<void> {
  for await (const event of options.client.events({ after: options.after, jobs: [options.job], signal: options.signal })) {
    const notice = noticeFor(options.job, event)
    if (notice) options.notify(notice)
    if (event.type === "state" && isFinal(event.state)) return
  }
}

/** Starts following a job in the background, with its own connection. Errors go to `onError`. */
export function followInBackground(options: {
  readonly job: string
  readonly after: number
  readonly notify: (notice: Notice) => void
  readonly onError: (error: unknown) => void
}): AbortController {
  const controller = new AbortController()
  openClient({ signal: controller.signal })
    .then((client) =>
      followJob({ ...options, client, signal: controller.signal }).finally(() => client.close()),
    )
    .catch((error: unknown) => {
      if (!controller.signal.aborted) options.onError(error)
    })
  return controller
}
