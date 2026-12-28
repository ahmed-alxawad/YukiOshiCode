import type { AgentsClient, Event, JobInfo, Methods } from "@yukioshi/agents"

/**
 * A stand-in for the agent backend client, until `@yukioshi/agents/testing` has the real fake.
 * It answers each method from a table and records the calls it got.
 */
export type Answers = { readonly [M in keyof Methods]?: Methods[M]["result"] | ((params: Methods[M]["params"]) => Methods[M]["result"]) }

export function standIn(answers: Answers, events: Event[] = []) {
  const calls: { method: string; params: unknown }[] = []
  const client: AgentsClient = {
    async call(method, params) {
      calls.push({ method, params })
      const answer = answers[method as keyof Methods] as unknown
      if (answer === undefined) throw new Error(`stand-in has no answer for ${method}`)
      return typeof answer === "function" ? (answer as (p: unknown) => unknown)(params) : answer
    },
    async *events() {
      for (const event of events) yield event
    },
    async *watchUsage() {},
    async close() {},
  } as AgentsClient
  return { client, calls }
}

export function job(overrides: Partial<JobInfo> = {}): JobInfo {
  return {
    id: "job-1",
    client_id: null,
    title: null,
    agent: "claude",
    model: null,
    state: "working",
    cwd: "/project",
    worktree: null,
    parent: null,
    native_session_id: null,
    created: 0,
    updated: 0,
    last_seq: 0,
    requests: [],
    tokens: { input: 0, output: 0, cache_read: 0, cache_write: 0, cost_usd: null },
    turns: 0,
    restarts: 0,
    held_until: null,
    error: null,
    ...overrides,
  }
}
