import type { JobInfo, JobResult } from "@yukioshi/agents/types"
import { plain } from "@yukioshi/core/background-agents/format"
import type { JobSetup } from "./dispatch"
import type { BackendOptions } from "./session"
import { noticeForState, type AgentNotice } from "./notices"

/** A job event the server sends to the TUI. Mirrors BackgroundAgentsEvent in packages/core (job.state, job.finished). */
export type HostJobEvent =
  | { readonly type: "job.state"; readonly job: JobInfo }
  | { readonly type: "job.finished"; readonly job: JobInfo; readonly result: JobResult }
  | { readonly type: "job.notice"; readonly job: JobInfo; readonly level: string; readonly text: string }

/**
 * What the TUI needs from the server. Each member is one server call; no backend logic lives here.
 * The server (BackgroundAgents) computes the settings, the policy and the job setup from `background_agents`.
 */
export interface AgentHost {
  /** Whether `background_agents` is on. When it is off the TUI subscribes to nothing and watches no job. */
  enabled(): Promise<boolean>
  /** The setup of a job for this agent and session. Throws when it cannot be read, so no job starts blind. */
  setup(agent: string, sessionID: string | undefined): Promise<JobSetup>
  /** The settings the backend starts with, from `background_agents`. */
  backend(): Promise<BackendOptions>
  /** Subscribes to job events. Returns the function that unsubscribes. */
  events(handler: (event: HostJobEvent) => void): () => void
}

/**
 * The host when the backend is off or missing. Its setup says the feature is disabled, so a `%` prompt goes
 * to the model as ordinary text and the rest of the TUI does not change.
 */
export const noAgentHost: AgentHost = {
  enabled: async () => false,
  setup: async () => ({
    enabled: false,
    reservePercent: 0,
    limits: { minutes: 0, turns: 0, costUsd: null },
    policy: {},
  }),
  backend: async () => ({}),
  events: () => () => {},
}

/** The notice a job event gives the user: a finished job, or one that waits for an answer. Other states are silent. */
export function noticeOfEvent(event: HostJobEvent): AgentNotice | undefined {
  // The text is the backend's, which quotes the agent: it is made plain before it reaches the terminal.
  if (event.type === "job.notice") {
    // The state notice below says the same and names the reason.
    if (event.job.state === "failed" && event.job.error) return noticeForState(event.job, "failed")
    return { variant: event.level === "info" ? "info" : "warning", title: "Agent job notice", message: `Job ${event.job.id}: ${plain(event.text)}` }
  }
  return noticeForState(event.job, event.job.state)
}

/**
 * Starts following the jobs when the feature is on: the job events and the running jobs. Returns the function that
 * stops it. With the feature off nothing is subscribed, so the server keeps no listener and no job is watched.
 */
export async function followJobs(
  host: AgentHost,
  session: { watchRunning(): Promise<void> },
  onEvent: (event: HostJobEvent) => void,
): Promise<() => void> {
  // A server without the route, or one that fails on it, counts as off: the rest of the TUI must go on.
  if (!(await host.enabled().catch(() => false))) return () => {}
  const unsubscribe = host.events(onEvent)
  void session.watchRunning()
  return unsubscribe
}
