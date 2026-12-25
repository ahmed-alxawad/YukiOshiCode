import type { AgentChoice, AgentsClient, Answer, JobInfo, JobSpec, PlanRequest, SendMode } from "@yukioshi/agents"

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

export function send(client: AgentsClient, job: string, text: string, mode?: SendMode): Promise<JobInfo> {
  return client.call("job.send", { job, text, mode })
}

export function answer(client: AgentsClient, job: string, request: string, decision: Answer): Promise<JobInfo> {
  return client.call("job.answer", { job, request, answer: decision })
}

export function stop(client: AgentsClient, job: string): Promise<JobInfo> {
  return client.call("job.stop", { job })
}

/** Continues a stopped or held job, and sends the optional text as its next turn. */
export async function resume(client: AgentsClient, job: string, text?: string): Promise<JobInfo> {
  const info = await client.call("job.resume", { job })
  if (text === undefined) return info
  return client.call("job.send", { job, text, mode: "queue" })
}

export function status(client: AgentsClient, job: string): Promise<JobInfo> {
  return client.call("job.get", { job })
}

export function jobs(client: AgentsClient): Promise<JobInfo[]> {
  return client.call("job.list", {})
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
