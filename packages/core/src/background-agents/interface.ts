// The interface of BackgroundAgents: the core service that starts, follows and stops background coding agents through
// the agent backend (packages/agents, a thin client). No backend logic lives here: each function is one backend call,
// plus the settings and policy that YukiOshi decides before it.
//
// Settings come from the top-level `background_agents` key (not `agents`, which holds agent definitions). Projects can
// only turn features off; `sandbox` and `env_keep` are taken from the user's own settings only.

import { Context } from "effect"
import type { Effect, Stream } from "effect"
import type { StartRequest } from "./request.js"
import type { AgentChoice, AgentKind, Answer, Event, JobInfo, JobResult, Network, Plan, PlanRequest, Policy, SendMode, UsageReport } from "@yukioshi/agents/types"
import type { EmbeddedProgram, VmOptions } from "@yukioshi/agents"

/** The settings of the feature with their defaults applied. Parsed from `background_agents` by the config code. */
export interface Settings {
  /** Default on. A project can turn it off, not on. */
  readonly enabled: boolean
  /** Quota kept back for the user, in percent of each agent's limit. Default 10. */
  readonly reservePercent: number
  /** Keep the backend running as a user service. Default off. */
  readonly keepRunning: boolean
  /** Job tools for the agents of a job. Absent when the user set none: then the project's trust decides. A project can only turn it off. */
  readonly jobTools?: boolean
  /** Run each job's agent inside the sandbox. User settings only. Default on. */
  readonly sandbox: boolean
  /** Refuse jobs unless the agent's own sandbox can run inside YukiOshi's. Default off. A project can only turn it on. */
  readonly requireAgentSandbox: boolean
  /** The network of a job unless its start names one: off, service (default) or full. A project can only narrow it. */
  readonly network: Network
  /**
   * Container protection of the jobs (`--agent-vm`, `--vm-image`): off by default, and a Docker or Podman engine with its
   * image when the user sets it. User settings only: a project can never set it.
   */
  readonly vm: VmOptions
  /** Extra host names for the service network, as the backend's `--allow-host`. User settings only. */
  readonly allowHosts: readonly string[]
  /** Variables of the child environment that an agent keeps, per agent. User settings only. */
  readonly envKeep: Partial<Record<AgentKind, readonly string[]>>
  /** Jobs that run at the same time. Default 8. */
  readonly maxRunning: number
  /** Default limits of one job. */
  readonly limits: { readonly minutes: number; readonly turns: number; readonly costUsd: number | null }
  /** Program to run for each agent. Looked up in PATH unless it is a full path. */
  readonly programs: Partial<Record<AgentKind, string>>
}

/** A failure a caller shows to the user: a setting out of range, a backend that cannot run, a job that does not exist. */
export interface BackgroundAgentsError {
  readonly _tag: "BackgroundAgentsError"
  readonly message: string
}

/** Events the service publishes for the TUI, the server and the notices (`noticeFor` in the old notify module). */
export type BackgroundAgentsEvent =
  | { readonly type: "job.event"; readonly job: string; readonly event: Event }
  | { readonly type: "job.state"; readonly job: JobInfo }
  | { readonly type: "job.finished"; readonly job: JobInfo; readonly result: JobResult }

export interface Interface {
  /** The settings in effect for this session, after the trust and user/project rules. */
  readonly settings: Effect.Effect<Settings, BackgroundAgentsError>
  /** Whether this folder's project is trusted, read now (not when the service started). Untrusted projects get no agents tool and no job tools by default. */
  readonly isTrusted: () => Promise<boolean>
  /** Whether a backend program can run in this build (embedded, or found). The tool is not registered without it. */
  readonly available: boolean
  /** The backend program named explicitly (YUKIOSHI_AGENTD), when there is one: the TUI connects with it too. */
  readonly program: string | undefined
  /** The copy of the backend this build embeds, when it has one. */
  readonly embedded: EmbeddedProgram | null
  /** Start a job. The spec is built from the request, the settings and the project folder (job.ts). */
  /** Start a job with the policy the caller computed for the session (never looser than its mode). */
  readonly start: (request: StartRequest, policy: Policy) => Effect.Effect<JobInfo, BackgroundAgentsError>
  /** Send text to a running job: steer it or queue it. */
  readonly send: (job: string, text: string, mode: SendMode, policy: Policy) => Effect.Effect<JobInfo, BackgroundAgentsError>
  /** Answer one open permission or question request of a job. */
  readonly answer: (job: string, request: string, decision: Answer) => Effect.Effect<JobInfo, BackgroundAgentsError>
  /** Stop a job. */
  readonly stop: (job: string) => Effect.Effect<JobInfo, BackgroundAgentsError>
  /** Resume a stopped or finished job, optionally with new text. */
  readonly resume: (job: string, policy: Policy, text?: string) => Effect.Effect<JobInfo, BackgroundAgentsError>
  readonly status: (job: string) => Effect.Effect<JobInfo, BackgroundAgentsError>
  /** Jobs of this folder; `all` lists every job the backend has. */
  readonly list: (options?: { readonly all?: boolean }) => Effect.Effect<readonly JobInfo[], BackgroundAgentsError>
  readonly result: (job: string) => Effect.Effect<JobResult, BackgroundAgentsError>
  /** Wait until the jobs end or the seconds pass; returns their state then. */
  readonly wait: (jobs: readonly string[], seconds?: number) => Effect.Effect<readonly JobInfo[], BackgroundAgentsError>
  /** Quota of the agents. `fresh` asks the backend for new numbers instead of its cache. */
  readonly usage: (agent?: AgentChoice, fresh?: boolean) => Effect.Effect<readonly UsageReport[], BackgroundAgentsError>
  /** A plan for a job, before it starts. */
  readonly plan: (request: Partial<PlanRequest>) => Effect.Effect<Plan, BackgroundAgentsError>
  /** Events of one job, or of every job when none is given. */
  readonly events: (job?: string) => Stream.Stream<BackgroundAgentsEvent, BackgroundAgentsError>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/BackgroundAgents") {}
