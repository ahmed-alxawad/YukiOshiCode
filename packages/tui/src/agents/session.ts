import type { AgentsClient, Connect } from "@yukioshi/agents/api"
import { noticeForState, type AgentNotice } from "./notices"

export type AgentSession = {
  /** Connects on first use. A backend that is not running is started now, never earlier. */
  client(): Promise<AgentsClient>
  close(): Promise<void>
}

export type AgentSessionOptions = {
  connect: Connect
  dataDir: string
  notify: (notice: AgentNotice) => void
}

export function createAgentSession(options: AgentSessionOptions): AgentSession {
  let connecting: Promise<AgentsClient> | undefined
  const watch = new AbortController()

  async function connectOnce(): Promise<AgentsClient> {
    const client = await options.connect({ dataDir: options.dataDir, startIfMissing: true })
    watchJobs(client, options.notify, watch.signal).catch((error: unknown) => {
      if (watch.signal.aborted) return
      options.notify({
        variant: "error",
        title: "Lost the agent backend",
        message: error instanceof Error ? error.message : String(error),
      })
    })
    return client
  }

  return {
    client() {
      connecting ??= connectOnce().catch((error: unknown) => {
        connecting = undefined
        throw error
      })
      return connecting
    },
    async close() {
      watch.abort()
      const client = await connecting?.catch(() => undefined)
      await client?.close()
    },
  }
}

/** Reports jobs that need the user, from the events after the ones already on record. */
async function watchJobs(client: AgentsClient, notify: (notice: AgentNotice) => void, signal: AbortSignal) {
  const jobs = await client.call("job.list", { all: true }, { signal })
  const after = jobs.reduce((latest, job) => Math.max(latest, job.last_seq), 0)
  for await (const event of client.events({ after, signal })) {
    if (event.type !== "state") continue
    const job = await client.call("job.get", { job: event.job }, { signal })
    const notice = noticeForState(job, event.state)
    if (notice) notify(notice)
  }
}
