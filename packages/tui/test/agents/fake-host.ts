import type { JobInfo } from "@yukioshi/agents/types"
import type { AgentHost, HostJobEvent } from "../../src/agents/host"
import type { JobSetup } from "../../src/agents/dispatch"
import type { BackendOptions } from "../../src/agents/session"

/** A host with fake data: its setup and backend settings are given, and tests emit job events by hand. */
export function fakeHost(options: { setup?: JobSetup | Error; backend?: BackendOptions; enabled?: boolean } = {}) {
  const handlers = new Set<(event: HostJobEvent) => void>()
  const host: AgentHost & { emit(event: HostJobEvent): void; subscribers(): number } = {
    setup: async () => {
      if (options.setup instanceof Error) throw options.setup
      if (!options.setup) throw new Error("fake host has no setup")
      return options.setup
    },
    backend: async () => options.backend ?? {},
    enabled: async () => options.enabled ?? true,
    events(handler) {
      handlers.add(handler)
      return () => handlers.delete(handler)
    },
    emit(event) {
      for (const handler of handlers) handler(event)
    },
    subscribers: () => handlers.size,
  }
  return host
}

export function fakeJob(state: JobInfo["state"], id = "j1"): JobInfo {
  return {
    id,
    client_id: null,
    title: null,
    agent: "claude",
    model: null,
    state,
    cwd: "/fake/project",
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
  }
}
