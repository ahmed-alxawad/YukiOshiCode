import type { JobInfo, JobResult } from "@yukioshi/agents/types"
import type { EmbeddedProgram } from "@yukioshi/agents"
import type { JobSetup } from "./dispatch"
import type { AgentHost, HostJobEvent } from "./host"
import type { BackendOptions } from "./session"
import { backendOptionsOfWire, type BackendWire } from "@yukioshi/core/background-agents/backend"

// The TUI's host over the server: the three calls and the event stream. It holds no settings and no policy: the server
// computes them from `background_agents`. The server answers with the same password check as its other routes.

export interface ServerEndpoint {
  readonly url: string
  readonly headers?: Record<string, string> | undefined
}

const SETUP = "/api/experimental/background-agents/setup"
const SETTINGS = "/api/experimental/background-agents/settings"
const EVENTS = "/api/event"
const JOB_EVENT = "background-agents.job"

interface JobChangedWire {
  readonly kind: "job.state" | "job.finished" | "job.notice"
  readonly job: string
  readonly info: JobInfo
  readonly result?: JobResult
  readonly notice?: { readonly level: string; readonly text: string }
}

export function serverAgentHost(
  endpoint: ServerEndpoint,
  directory: string | undefined,
  fetcher: (input: string | URL, init?: RequestInit) => Promise<Response> = fetch,
): AgentHost {
  const url = (path: string, query: ReadonlyArray<readonly [string, string | readonly string[] | undefined]>) => {
    const target = new URL(path, endpoint.url)
    if (directory !== undefined) target.searchParams.set("location[directory]", directory)
    for (const [name, value] of query) {
      if (value === undefined) continue
      for (const item of typeof value === "string" ? [value] : value) target.searchParams.append(name, item)
    }
    return target
  }
  const get = async <T>(path: string, query: ReadonlyArray<readonly [string, string | undefined]>): Promise<T> => {
    const response = await fetcher(url(path, query), { headers: endpoint.headers })
    if (!response.ok) throw new Error(`The server answered ${response.status} for ${path}.`)
    // The server answers with its location and the data of the call.
    return ((await response.json()) as { readonly data: T }).data
  }
  return {
    enabled: async () => (await get<{ readonly enabled: boolean }>(SETTINGS, [])).enabled,
    setup: (agent, sessionID) =>
      get<JobSetup>(SETUP, [
        ["agent", agent],
        ["sessionID", sessionID],
      ]),
    backend: async () => {
      // The same fields the server's route builds with backendWireOf; the program and the embedded copy come with them.
      // `null` means "none": it must not reach the connection, which would take it for a path.
      const { program, embedded, ...settings } = await get<
        BackendWire & { readonly program: string | null; readonly embedded: EmbeddedProgram | null }
      >(SETTINGS, [])
      const options: BackendOptions = {
        ...backendOptionsOfWire(settings),
        ...(program === null ? {} : { program }),
        ...(embedded === null ? {} : { embedded }),
      }
      return options
    },
    events: (handler) => {
      const controller = new AbortController()
      void readJobEvents(endpoint, url(EVENTS, [["types", [JOB_EVENT]]]), fetcher, controller.signal, (wire) => {
        const event: HostJobEvent | undefined =
          wire.kind === "job.notice"
            ? wire.notice === undefined ? undefined : { type: "job.notice", job: wire.info, level: wire.notice.level, text: wire.notice.text }
            : wire.kind === "job.finished" && wire.result !== undefined
              ? { type: "job.finished", job: wire.info, result: wire.result }
              : { type: "job.state", job: wire.info }
        if (event !== undefined) handler(event)
      }).catch(() => undefined)
      return () => controller.abort()
    },
  }
}

// Reads the server's event stream and hands each job event to the handler. A line that is not a job event is skipped.
async function readJobEvents(
  endpoint: ServerEndpoint,
  target: URL,
  fetcher: (input: string | URL, init?: RequestInit) => Promise<Response>,
  signal: AbortSignal,
  onEvent: (event: JobChangedWire) => void,
): Promise<void> {
  const response = await fetcher(target, { headers: endpoint.headers, signal })
  if (!response.ok || response.body === null) return
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader()
  let buffer = ""
  while (!signal.aborted) {
    const next = await reader.read()
    if (next.done) return
    buffer += next.value
    let end = buffer.indexOf("\n\n")
    while (end >= 0) {
      const frame = buffer.slice(0, end)
      buffer = buffer.slice(end + 2)
      const data = frame.split("\n").filter((line) => line.startsWith("data: ")).map((line) => line.slice(6)).join("\n")
      if (data !== "") {
        const parsed = JSON.parse(data) as { readonly type?: string; readonly data?: JobChangedWire }
        if (parsed.type === JOB_EVENT && parsed.data !== undefined) onEvent(parsed.data)
      }
      end = buffer.indexOf("\n\n")
    }
  }
}
