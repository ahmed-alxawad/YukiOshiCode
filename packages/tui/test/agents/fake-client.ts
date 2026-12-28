// Stand-in for the backend client until @yukioshi/agents ships its own fake.

type Handler = (params: any) => unknown

export type FakeClient = ReturnType<typeof fakeClient>

export function fakeClient(
  handlers: Record<string, Handler> = {},
  events: (Record<string, unknown> & { seq: number })[] = [],
) {
  const calls: { method: string; params: unknown }[] = []
  let closed = false
  let eventsEnded = false
  return {
    calls,
    get closed() {
      return closed
    },
    get eventsEnded() {
      return eventsEnded
    },
    async call(method: string, params: unknown) {
      calls.push({ method, params })
      const handler = handlers[method]
      if (!handler) throw new Error(`no handler for ${method}`)
      return handler(params)
    },
    async *events(options?: { after?: number; signal?: AbortSignal }) {
      for (const event of events) {
        if (event.seq > (options?.after ?? 0)) yield event
      }
      // An aborted signal ends the stream at once, as the backend client does.
      await new Promise<void>((resolve) => {
        if (options?.signal?.aborted) return resolve()
        options?.signal?.addEventListener("abort", () => resolve())
      })
      eventsEnded = true
    },
    async close() {
      closed = true
    },
  }
}
