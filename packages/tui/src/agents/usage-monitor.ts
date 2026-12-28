import { createSignal, type Accessor } from "solid-js"
import type { JobCost, UsageNotice, UsageReport, UsageSnapshot } from "@yukioshi/agents/types"
import type { AgentsClient } from "@yukioshi/agents/api"
import { AgentsError } from "@yukioshi/agents"
import { agentName, formatResetIn } from "./format"
import type { AgentNotice } from "./notices"
import type { UsageEntry } from "./usage-line"

/** The last snapshot the watcher sent, and whether a watch is open. Read by the sidebar block and the usage dialog. */
export type UsageStore = {
  reports: Accessor<UsageReport[]>
  costs: Accessor<JobCost[]>
  /** True while this window watches usage; false when the monitor is off or the backend cannot watch. */
  watching: Accessor<boolean>
  /** The one short hint of why usage is unavailable (an older backend, or none that watches usage); undefined otherwise. */
  unavailable: Accessor<string | undefined>
  set(snapshot: UsageSnapshot): void
  setWatching(on: boolean): void
  setUnavailable(hint: string | undefined): void
}

/** Shown in the sidebar when the running backend cannot watch usage passively. A job start is what restarts an older one. */
export const OLDER_BACKEND_HINT = "agent backend is older; a job start restarts it"
/** Shown when the backend answers but has no usage watch (an older protocol without the route). */
export const NO_WATCH_HINT = "agent backend has no usage watch"

export function createUsageStore(): UsageStore {
  const [reports, setReports] = createSignal<UsageReport[]>([])
  const [costs, setCosts] = createSignal<JobCost[]>([])
  const [watching, setWatching] = createSignal(false)
  const [unavailable, setUnavailable] = createSignal<string | undefined>(undefined)
  return {
    reports,
    costs,
    watching,
    unavailable,
    set(snapshot) {
      setReports(snapshot.reports)
      setCosts(snapshot.costs)
    },
    setWatching,
    setUnavailable,
  }
}

/** The sidebar entries of the usage reports: one per agent. */
export function usageEntries(reports: readonly UsageReport[]): UsageEntry[] {
  return reports.map((report) => ({ name: agentName(report.agent), windows: report.windows, fetched: report.fetched }))
}

/** The key that makes a notice come once: the same agent, window, reset period and level. */
export function noticeKey(notice: UsageNotice) {
  return [notice.agent, notice.window, notice.resets_at ?? "", notice.level].join("|")
}

const TITLES: Record<UsageNotice["level"], string> = {
  "20": "Usage at 20%",
  "5": "Usage at 5%",
  empty: "Usage used up",
  back: "Usage back",
}

/** The toast of a usage notice. */
export function usageNoticeText(notice: UsageNotice, now: number): AgentNotice {
  const window = `${agentName(notice.agent)} ${notice.window}`
  const left = `${Math.round(notice.percent_left)}% left`
  const reset = formatResetIn(notice.resets_at, now)
  const message =
    notice.level === "empty"
      ? `${window} is used up; ${reset}.`
      : notice.level === "back"
        ? `${window} is back: ${left}; ${reset}.`
        : `${window}: ${left}; ${reset}.`
  return { variant: notice.level === "back" ? "success" : "warning", title: TITLES[notice.level], message }
}

export type UsageFeedHandlers = {
  changed(snapshot: UsageSnapshot): void
  notice(notice: UsageNotice): void
}

/**
 * Reads the usage updates of one watch until the signal ends it. Each notice reaches the handler once per window:
 * a notice that comes again (after a reconnect) is dropped here too. It starts nothing and reads nothing else.
 */
export async function watchUsageFeed(client: Pick<AgentsClient, "watchUsage">, signal: AbortSignal, handlers: UsageFeedHandlers) {
  const seen = new Set<string>()
  for await (const update of client.watchUsage({ signal })) {
    if (signal.aborted) break
    if (update.type === "changed") {
      handlers.changed({ reports: update.reports, costs: update.costs })
      continue
    }
    const key = noticeKey(update)
    if (seen.has(key)) continue
    seen.add(key)
    handlers.notice(update)
  }
}

/** Errors that mean "usage cannot be watched from this backend" rather than a fault: the sidebar says so, with no toast. */
function unavailableHint(error: unknown): string | undefined {
  if (!(error instanceof AgentsError)) return undefined
  if (error.code === "version" || error.code === "older_busy") return OLDER_BACKEND_HINT
  return undefined
}

export type UsageMonitorOptions = {
  /** The setting: the monitor is off when false. */
  enabled: boolean
  /** Whether background agents are on. The monitor is off with them. */
  backgroundAgents: () => Promise<boolean>
  /**
   * The watch of the running backend, passive: it never starts one and never asks an older one to finish. Asked only
   * when the monitor is on.
   */
  client: () => Promise<Pick<AgentsClient, "watchUsage">>
  store: UsageStore
  notify: (notice: AgentNotice) => void
  now?: () => number
}

/**
 * Starts the usage watch of this window when the setting and background agents are on. With either off, nothing is
 * subscribed and no client is asked for. Returns the function that ends the watch.
 */
export function startUsageMonitor(options: UsageMonitorOptions): () => void {
  if (!options.enabled) return () => {}
  const controller = new AbortController()
  const now = options.now ?? Date.now
  void (async () => {
    if (!(await options.backgroundAgents().catch(() => false))) return
    if (controller.signal.aborted) return
    const client = await options.client()
    if (controller.signal.aborted) return
    options.store.setUnavailable(undefined)
    options.store.setWatching(true)
    await watchUsageFeed(client, controller.signal, {
      changed: (snapshot) => options.store.set(snapshot),
      notice: (notice) => options.notify(usageNoticeText(notice, now())),
    })
    // The watch ended without a stop by the user: a backend with no usage watch ends it quietly.
    if (!controller.signal.aborted) options.store.setUnavailable(NO_WATCH_HINT)
  })()
    .catch((error: unknown) => {
      if (controller.signal.aborted) return
      const hint = unavailableHint(error)
      if (hint !== undefined) {
        options.store.setUnavailable(hint)
        return
      }
      options.notify({
        variant: "error",
        title: "Usage monitor stopped",
        message: error instanceof Error ? error.message : String(error),
      })
    })
    .finally(() => options.store.setWatching(false))
  return () => controller.abort()
}
