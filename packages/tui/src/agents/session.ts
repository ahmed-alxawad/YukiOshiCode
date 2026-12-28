import { lastSeq } from "@yukioshi/core/background-agents/list"
import type { AgentsClient, Connect, ConnectOptions } from "@yukioshi/agents/api"
import { AgentsError, type SettingsNotice } from "@yukioshi/agents"
import { isWarningNotice, settingsNoticeText } from "@yukioshi/core/background-agents/settings-notice"
import { pausedClient, readPause, type PauseState } from "@yukioshi/core/background-agents/pause"
import { holdQueueOnConnect } from "@yukioshi/core/background-agents/queue-pause"
import { noticeForState, type AgentNotice } from "./notices"

export type AgentSession = {
  /** Connects on first use. A backend that is not running is started now, never earlier. */
  client(): Promise<AgentsClient>
  /** Reports the jobs of a backend that is already running. Never starts one. */
  watchRunning(): Promise<void>
  /** Whether the user paused the background agents (`yukioshi jobs pause`). Read from the data folder at each call. */
  pause(): Promise<PauseState>
  close(): Promise<void>
}

export type AgentSessionOptions = {
  connect: Connect
  dataDir: string
  notify: (notice: AgentNotice) => void
  /** The settings a backend is started with, read from the configuration when it is started. */
  backend?: () => Promise<BackendOptions>
  /** Whether the session raises the notices of job states itself. The server's job events give them when it is set false. */
  jobNotices?: boolean
  /** Asked when an older backend with running jobs must be restarted; false (or no asker) leaves it running. */
  confirmRestart?: (message: string) => Promise<boolean>
}

export type BackendOptions = Pick<ConnectOptions, "keepRunning" | "maxRunning" | "programs" | "allowHosts" | "sandbox" | "envKeep" | "vm" | "requireAgentSandbox" | "program" | "embedded">

export function createAgentSession(options: AgentSessionOptions): AgentSession {
  let connecting: Promise<AgentsClient> | undefined
  const watch = new AbortController()

  // What a connection says about a change of the backend's settings is shown as a toast.
  const settingsToasts = (notices: readonly SettingsNotice[]) => {
    for (const notice of notices) {
      options.notify({
        variant: isWarningNotice(notice) ? "warning" : "info",
        title: "Agent settings",
        message: settingsNoticeText(notice),
      })
    }
  }

  // Every connection passes the user's settings, so a running backend takes them at once (see connect).
  async function connectToStart(): Promise<AgentsClient> {
    const settings = options.backend ? await options.backend() : {}
    const connect = (restartOlder?: boolean) =>
      options.connect({
        dataDir: options.dataDir,
        startIfMissing: true,
        ...settings,
        ...(restartOlder ? { restartOlder } : {}),
        onSettings: settingsToasts,
        currentSettings: options.backend,
      })
    return connect().catch(async (error: unknown) => {
      if (!(error instanceof AgentsError) || error.code !== "older_busy") throw error
      if (!(await options.confirmRestart?.(error.message))) throw error
      return connect(true)
    })
  }

  // Both ways to a client (connect on first use, and a running backend) pass here, so the pause is checked once for
  // every call the TUI makes. The state is read from the data folder, which the TUI shares with `yukioshi jobs pause`.
  function watched(raw: AgentsClient): AgentsClient {
    // The usage watch is a read, not a new job, so a pause does not stop it: it is passed to the raw client as it is.
    const client: AgentsClient = { ...pausedClient(raw, () => readPause(options.dataDir)), watchUsage: (watch) => raw.watchUsage(watch) }
    // A paused user holds the backend queue too: the connect makes it stricter only (see holdQueueOnConnect).
    readPause(options.dataDir).then((state) => holdQueueOnConnect(raw, state.paused)).catch(() => undefined)
    watchJobs(client, options.notify, watch.signal, options.jobNotices ?? true).catch((error: unknown) => {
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
    pause: () => readPause(options.dataDir),
    client() {
      connecting ??= connectToStart()
        .then(watched)
        .catch((error: unknown) => {
          connecting = undefined
          throw error
        })
      return connecting
    },
    async watchRunning() {
      if (connecting) return
      // The settings are read like those of a start: a connection to a running backend takes them too.
      let settings = {}
      try {
        settings = options.backend ? await options.backend() : {}
      } catch (error) {
        // Without the settings no connection is made: it would be used for jobs with whatever the backend has.
        options.notify({ variant: "error", title: "Agent backend", message: errorText(error) })
        return
      }
      const client = await options
        .connect({
          dataDir: options.dataDir,
          startIfMissing: false,
          ...settings,
          onSettings: settingsToasts,
          currentSettings: options.backend,
        })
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
async function watchJobs(
  client: AgentsClient,
  notify: (notice: AgentNotice) => void,
  signal: AbortSignal,
  jobNotices: boolean,
) {
  const after = await lastSeq(client, signal)
  for await (const event of client.events({ after, signal })) {
    if (event.type !== "state") continue
    const job = await client.call("job.get", { job: event.job }, { signal })
    const notice = noticeForState(job, event.state)
    if (notice && jobNotices) notify(notice)
  }
}
