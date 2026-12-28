import type {
  AgentChoice,
  AgentInfo,
  AgentKind,
  SessionListing,
  Answer,
  Event,
  JobInfo,
  JobResult,
  JobState,
  JobSpec,
  Plan,
  PlanRequest,
  Policy,
  ResumeCommand,
  ScreenText,
  SendMode,
  UsageReport,
  UsageSnapshot,
  UsageUpdate,
} from "./types"
import type { SettingsNotice } from "./settings"

/** Every call the backend answers: parameters and result by method name. */
export interface Methods {
  "agents.list": { params: Record<string, never>; result: AgentInfo[] }
  "job.start": { params: JobSpec; result: JobInfo }
  "job.send": { params: { job: string; text: string; mode?: SendMode; policy: Policy; widen_network?: boolean }; result: JobInfo }
  "job.answer": { params: { job: string; request: string; answer: Answer }; result: JobInfo }
  "job.interrupt": { params: { job: string }; result: JobInfo }
  "job.stop": { params: { job: string }; result: JobInfo }
  "job.resume": { params: { job: string; policy: Policy; widen_network?: boolean }; result: JobInfo }
  "job.get": { params: { job: string }; result: JobInfo }
  "job.resume_command": { params: { job: string }; result: ResumeCommand }
  /** What the screen of a terminal shows. Only the user may read; an agent may not. */
  "terminal.read": {
    params: { terminal: string; lines?: number; bytes?: number; only_new?: boolean }
    result: ScreenText
  }
  "job.list": {
    params: {
      all?: boolean
      limit?: number
      after?: string
      order?: "oldest" | "newest"
      state?: JobState | JobState[]
      prefix?: string
    }
    result: JobInfo[]
  }
  /** Changes the title only. The user's own client only: an agent's child is refused. */
  "job.rename": { params: { job: string; title: string }; result: JobInfo }
  "session.list": { params: { agent: AgentKind; folder: string }; result: SessionListing }
  "job.result": { params: { job: string }; result: JobResult }
  /** Returns when one of the jobs needs an answer, is idle or has ended, or when the time is up. */
  "job.wait": { params: { jobs: string[]; seconds?: number }; result: JobInfo[] }
  "usage.get": { params: { agent?: AgentChoice; fresh?: boolean }; result: UsageReport[] }
  /** While `on`, this connection counts as an open window and is told about usage changes. */
  "usage.watch": { params: { on: boolean }; result: UsageSnapshot }
  "plan.preview": { params: Partial<PlanRequest>; result: Plan }
  /** The backend's queue of waiting and held jobs (see the user's `yukioshi jobs pause`). Not for agents: refused. */
  "jobs.pause": { params: Record<string, never>; result: { queue_paused: boolean } }
  "jobs.resume_queue": { params: Record<string, never>; result: { queue_paused: boolean } }
}

export interface AgentsClient {
  call<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
    options?: { signal?: AbortSignal },
  ): Promise<Methods[M]["result"]>
  /** Replays events after `after`, then stays live until the signal ends it. */
  events(options?: { after?: number; jobs?: string[]; signal?: AbortSignal }): AsyncIterable<Event>
  /**
   * Usage as the backend watches it, until the signal ends it: first the current snapshot, then every change and
   * notice. Reconnects by itself. Ends at once when the backend is older and cannot watch.
   */
  watchUsage(options?: { signal?: AbortSignal }): AsyncIterable<UsageUpdate>
  close(): Promise<void>
}

/** Where the build keeps the backend: `file` is readable, `sha256` is its hex digest. */
export interface EmbeddedProgram {
  file: string
  sha256: string
  version: string
  /**
   * Windows only: the AppContainer launcher for the jobs, unpacked beside the backend as yukioshi-sandbox-windows.exe.
   * Absent on other systems and in a build without it.
   */
  sandboxLauncher?: { readonly file: string; readonly sha256: string }
}

/**
 * Container protection of the jobs, given to a backend started now (`--agent-vm`, `--vm-image`). Fixed at its start.
 * `image` is required unless the engine is off; the backend never pulls it.
 */
export interface VmOptions {
  readonly engine: "off" | "docker" | "podman"
  readonly image?: string
}

export interface ConnectOptions {
  /** YukiOshi's data folder. The backend keeps its files in `agents` below it. */
  dataDir: string
  /** The backend program. Without it, the copy embedded in this build is used. */
  program?: string
  /**
   * The copy of the backend that this build embeds, or null when the build has none. The client
   * cannot find it by itself: the release build generates the module that describes it.
   */
  embedded?: EmbeddedProgram | null
  /** Do not start a backend when none is running. */
  startIfMissing?: boolean
  /**
   * The user said to restart an older backend that still runs jobs (error `older_busy`): it is ended now, saves its
   * jobs, and the new one goes on with them.
   */
  restartOlder?: boolean
  /** A backend started now stays up with no client attached. One that is running keeps its setting. */
  keepRunning?: boolean
  /** A backend started now runs these programs for the agents. The others are found in PATH. */
  programs?: Partial<Record<AgentKind, string>>
  /** Jobs that run at the same time in a backend started now. The others wait in the queue. */
  maxRunning?: number
  /** Refuse background jobs unless their agent's own sandbox can run inside YukiOshi's sandbox. */
  requireAgentSandbox?: boolean
  /** Extra hosts for the service network, given to a backend started now (`--allow-host`). Fixed at its start. */
  allowHosts?: readonly string[]
  /** The OS sandbox of the jobs in a backend started now (`--agent-sandbox`). Fixed at its start. */
  sandbox?: boolean
  /** Variables each agent's jobs keep from the environment, in a backend started now (`--env-keep agent=NAME`). */
  envKeep?: Partial<Record<AgentKind, readonly string[]>>
  /** Container protection of the jobs in a backend started now (`--agent-vm`, `--vm-image`). Fixed at its start. */
  vm?: VmOptions
  /**
   * Told the changes when a running backend is given these settings: what is stricter, what counts from the next
   * session, or what it refused. Not called when nothing changed or nothing could be compared.
   */
  onSettings?: (notices: readonly SettingsNotice[]) => void
  /**
   * Read again at each reconnect of the client, so that the settings of a reconnect are the user's as they are now. The
   * values it gives take the place of the ones above; without it, a reconnect uses the options of the first connection.
   */
  currentSettings?: () => Promise<Partial<ConnectOptions>>
  signal?: AbortSignal
}

export type Connect = (options: ConnectOptions) => Promise<AgentsClient>
