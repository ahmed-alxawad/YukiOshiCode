import { listJobs } from "./list.js"
import { AgentsError } from "@yukioshi/agents"
import type {
  AgentChoice,
  AgentsClient,
  Answer,
  JobInfo,
  JobSpec,
  PlanRequest,
  Policy,
  SendMode,
} from "@yukioshi/agents"

/**
 * The operations behind the command and the model tool. Each one is one call to the backend, so the
 * command, the stdin mode and the tool all behave the same.
 */

export function list(client: AgentsClient) {
  return client.call("agents.list", {})
}

export function start(client: AgentsClient, spec: JobSpec): Promise<JobInfo> {
  return client.call("job.start", spec)
}

export function send(
  client: AgentsClient,
  job: string,
  text: string,
  policy: Policy,
  mode?: SendMode,
  widen?: boolean,
): Promise<JobInfo> {
  return client.call("job.send", { job, text, mode, policy, ...(widen ? { widen_network: true } : {}) })
}

export function answer(client: AgentsClient, job: string, request: string, decision: Answer): Promise<JobInfo> {
  return client.call("job.answer", { job, request, answer: decision })
}

export function stop(client: AgentsClient, job: string): Promise<JobInfo> {
  return client.call("job.stop", { job })
}

/** Continues a stopped or held job, and sends the optional text as its next turn. */
export async function resume(
  client: AgentsClient,
  job: string,
  policy: Policy,
  text?: string,
  widen?: boolean,
): Promise<JobInfo> {
  const wider = widen ? { widen_network: true } : {}
  const info = await client.call("job.resume", { job, policy, ...wider })
  if (text === undefined) return info
  return client.call("job.send", { job, text, mode: "queue", policy, ...wider })
}

export function status(client: AgentsClient, job: string): Promise<JobInfo> {
  return client.call("job.get", { job })
}

/** The jobs that have not ended, then the newest ended ones. */
export function jobs(client: AgentsClient, keep?: (job: JobInfo) => boolean): Promise<JobInfo[]> {
  return listJobs(client, { keep }).then((found) => found.jobs)
}

/** The backend answers this when it is older than job.rename. */
const METHOD_NOT_FOUND = -32601

/** Changes the title of a job. A backend older than the method is named in words the user can act on. */
export function rename(client: AgentsClient, job: string, title: string): Promise<JobInfo> {
  return client.call("job.rename", { job, title }).catch((error: unknown) => {
    if (error instanceof AgentsError && error.rpcCode === METHOD_NOT_FOUND) {
      throw new Error("This agent backend is older and cannot rename jobs. Update YukiOshi Code.")
    }
    throw error
  })
}

export function result(client: AgentsClient, job: string) {
  return client.call("job.result", { job })
}

export function wait(client: AgentsClient, jobs: string[], seconds?: number, signal?: AbortSignal) {
  return client.call("job.wait", { jobs, seconds }, { signal })
}

export function usage(client: AgentsClient, agent?: AgentChoice, fresh?: boolean) {
  return client.call("usage.get", { agent, fresh })
}

export function plan(client: AgentsClient, request: Partial<PlanRequest>) {
  return client.call("plan.preview", request)
}
