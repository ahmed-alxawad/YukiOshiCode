import type { AgentsClient, Connect, EmbeddedProgram, SettingsNotice } from "@yukioshi/agents"
import type { Settings } from "./interface.js"

/** The settings a backend is started with. A backend that is already running keeps its own. */
export type BackendSettings = Pick<Settings, "keepRunning" | "maxRunning" | "programs" | "allowHosts" | "sandbox" | "envKeep" | "vm" | "requireAgentSandbox">

export interface OpenOptions {
  /** The data folder of this user. The backend keeps its files in `agents` below it. */
  readonly dataDir: string
  /**
   * The backend this build embeds, or null when it has none. Passed in by the program: core does not know which
   * build it runs in.
   */
  readonly embedded: EmbeddedProgram | null
  /** The backend program named in the environment (tests and development). Wins over the embedded copy. */
  readonly program?: string
  /** The connection function of @yukioshi/agents, or a test double. */
  readonly connect: Connect
  readonly signal?: AbortSignal
  /** Used when this call starts the backend. A backend that runs keeps the settings it started with. */
  readonly backend?: Partial<BackendSettings>
  /** Told the changes a running backend reports for these settings (see settingsNoticeText). */
  readonly onSettings?: (notices: readonly SettingsNotice[]) => void
}

/** Connects to the agent backend of this user, starting it when no client has yet. */
export function openClient(options: OpenOptions): Promise<AgentsClient> {
  return options.connect({
    dataDir: options.dataDir,
    program: options.program,
    embedded: options.embedded,
    startIfMissing: true,
    signal: options.signal,
    // Every field as it is: a list of names here would drop the next one.
    ...options.backend,
    onSettings: options.onSettings,
  })
}
