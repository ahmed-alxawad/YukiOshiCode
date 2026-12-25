import type {
  AgentChoice,
  AgentInfo,
  Answer,
  Event,
  JobInfo,
  JobResult,
  JobSpec,
  Plan,
  PlanRequest,
  SendMode,
  UsageReport,
} from "./types"

/** Every call the backend answers: parameters and result by method name. */
export interface Methods {
  "agents.list": { params: Record<string, never>; result: AgentInfo[] }
  "job.start": { params: JobSpec; result: JobInfo }
  "job.send": { params: { job: string; text: string; mode?: SendMode }; result: JobInfo }
  "job.answer": { params: { job: string; request: string; answer: Answer }; result: JobInfo }
  "job.interrupt": { params: { job: string }; result: JobInfo }
  "job.stop": { params: { job: string }; result: JobInfo }
  "job.resume": { params: { job: string }; result: JobInfo }
  "job.get": { params: { job: string }; result: JobInfo }
  "job.list": { params: { all?: boolean }; result: JobInfo[] }
  "job.result": { params: { job: string }; result: JobResult }
  /** Returns when one of the jobs needs an answer, is idle or has ended, or when the time is up. */
  "job.wait": { params: { jobs: string[]; seconds?: number }; result: JobInfo[] }
  "usage.get": { params: { agent?: AgentChoice; fresh?: boolean }; result: UsageReport[] }
  "plan.preview": { params: Partial<PlanRequest>; result: Plan }
}

export interface AgentsClient {
  call<M extends keyof Methods>(
    method: M,
    params: Methods[M]["params"],
    options?: { signal?: AbortSignal },
  ): Promise<Methods[M]["result"]>
  /** Replays events after `after`, then stays live until the signal ends it. */
  events(options?: { after?: number; jobs?: string[]; signal?: AbortSignal }): AsyncIterable<Event>
  close(): Promise<void>
}

export interface ConnectOptions {
  /** YukiOshi's data folder. The backend keeps its files in `agents` below it. */
  dataDir: string
  /** The backend program. Without it, the one shipped inside YukiOshi Code is used. */
  program?: string
  /** Do not start a backend when none is running. */
  startIfMissing?: boolean
  signal?: AbortSignal
}

export type Connect = (options: ConnectOptions) => Promise<AgentsClient>
