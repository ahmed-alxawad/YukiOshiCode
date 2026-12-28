import type { SessionMessageInfo, SessionStatsInfo } from "@yukioshi/client"
import { cacheHitRate } from "@yukioshi/core/session/usage"
import { TokenUsage } from "@yukioshi/schema/token-usage"

export type UsagePeriod = { label: string; from: number }

export type UsageHistoryRow = { label: string; cost: number; tokens: number; cacheRate?: number }

export type UsageHistoryClient = {
  api: {
    experimental: {
      session: {
        stats: (input: { from: number; timezone: string; tools: "none" }) => Promise<SessionStatsInfo>
      }
    }
  }
}

const DAY = 24 * 60 * 60 * 1000
const money = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" })
const compact = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 })

/** Today starts at local midnight; the other periods are rolling windows. */
export function usageHistoryPeriods(now: Date): UsagePeriod[] {
  const midnight = new Date(now)
  midnight.setHours(0, 0, 0, 0)
  return [
    { label: "Today", from: midnight.getTime() },
    { label: "Last 7 days", from: now.getTime() - 7 * DAY },
    { label: "Last 30 days", from: now.getTime() - 30 * DAY },
  ]
}

export function usageHistoryRow(label: string, stats: SessionStatsInfo): UsageHistoryRow {
  return {
    label,
    cost: stats.cost,
    tokens: TokenUsage.total(stats.tokens),
    cacheRate: cacheHitRate(stats.tokens.cache.read, stats.tokens.input),
  }
}

/** One stats request per period, all projects. The server aggregates, so the dialog keeps no history itself. */
export async function loadUsageHistory(
  client: UsageHistoryClient,
  now: Date,
  timezone: string,
): Promise<UsageHistoryRow[]> {
  const periods = usageHistoryPeriods(now)
  const stats = await Promise.all(
    periods.map((period) => client.api.experimental.session.stats({ from: period.from, timezone, tools: "none" })),
  )
  return periods.map((period, index) => usageHistoryRow(period.label, stats[index]!))
}

export function formatUsageHistory(row: UsageHistoryRow) {
  const cache = row.cacheRate === undefined ? "" : ` · cache ${row.cacheRate}%`
  return `${money.format(row.cost)} · ${compact.format(row.tokens)} tokens${cache}`
}

export type SessionUsage = {
  model?: string
  input: number
  output: number
  cached: number
  cost: number
}

/** The tokens and cost of one session, from its assistant messages. The last model used is the one shown. */
export function sessionUsageSummary(messages: ReadonlyArray<SessionMessageInfo>): SessionUsage {
  return messages.reduce<SessionUsage>(
    (sum, message) => {
      if (message.type !== "assistant") return sum
      return {
        model: message.model.id,
        input: sum.input + (message.tokens?.input ?? 0),
        output: sum.output + (message.tokens?.output ?? 0),
        cached: sum.cached + (message.tokens?.cache.read ?? 0),
        cost: sum.cost + (message.cost ?? 0),
      }
    },
    { input: 0, output: 0, cached: 0, cost: 0 },
  )
}

export function formatSessionUsage(usage: SessionUsage) {
  return `${compact.format(usage.input)} in · ${compact.format(usage.output)} out · ${compact.format(usage.cached)} cached · ${money.format(usage.cost)}`
}
