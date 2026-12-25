import type { AgentsClient, Connect } from "@yukioshi/agents/api"
import { AgentsError } from "@yukioshi/agents"
import { noticeForState, type AgentNotice } from "./notices"

export type AgentSession = {
  /** Connects on first use. A backend that is not running is started now, never earlier. */
  client(): Promise<AgentsClient>
  /** Reports the jobs of a backend that is already running. Never starts one. */
  watchRunning(): Promise<void>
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

  function watched(client: AgentsClient): AgentsClient {
    watchJobs(client, options.notify, watch.signal).catch((error: unknown) => {
      if (watch.signal.aborted) return
      options.notify({
        variant: "error",
        title: "Lost the agent backend",
        message: errorText(error),
      })
    })
    return client
  }

  return {
    client() {
      connecting ??= options
        .connect({ dataDir: options.dataDir, startIfMissing: true })
        .then(watched)
        .catch((error: unknown) => {
          connecting = undefined
          throw error
        })
      return connecting
    },
    async watchRunning() {
      if (connecting) return
      const client = await options
        .connect({ dataDir: options.dataDir, startIfMissing: false })
        .catch((error: unknown) => {
          if (!isNotRunning(error)) {
            options.notify({ variant: "error", title: "Agent backend", message: errorText(error) })
          }
          return undefined
        })
      if (!client) return
      if (connecting) {
        await client.close()
        return
      }
      connecting = Promise.resolve(watched(client))
    },
    async close() {
      watch.abort()
      const client = await connecting?.catch(() => undefined)
      await client?.close()
    },
  }
}

function isNotRunning(error: unknown) {
  return error instanceof AgentsError && error.code === "not_running"
}

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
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
