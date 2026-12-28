export * as Budget from "./budget.js"

import { ConfigBudget } from "@yukioshi/schema/config/budget"
import type { Entry } from "@yukioshi/schema/config"
import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Context, Effect, Layer } from "effect"
import { Config } from "./config.js"
import { Database } from "./database/database.js"
import { SessionTable } from "./session/sql.js"

type LimitKind = "session" | "daily" | "monthly"
type Unit = "cost" | "tokens"
type Check = { kind: LimitKind; unit: Unit; limit: number; used: number }

export type Usage = { cost: number; tokens: number }
export type UsageRow = {
  id: string
  parentID?: string
  cost?: number
  tokens?: { input: number; output: number; reasoning: number }
  time: { created: number; updated: number }
}
export type Decision = { allowed: boolean; warning?: string; exceeded?: string; usage: Usage }

export function startOfDay(now: number) {
  const date = new Date(now)
  date.setHours(0, 0, 0, 0)
  return date.getTime()
}

export function startOfMonth(now: number) {
  const date = new Date(now)
  date.setDate(1)
  date.setHours(0, 0, 0, 0)
  return date.getTime()
}

/** Cost and tokens of a session with its subagents (when `rootID` is given), or of every row updated since `since`. */
export function usageTotals(rows: readonly UsageRow[], since?: number, rootID?: string): Usage {
  const children = new Map<string, string[]>()
  for (const row of rows) {
    if (!row.parentID) continue
    children.set(row.parentID, [...(children.get(row.parentID) ?? []), row.id])
  }
  const included = rootID === undefined ? undefined : new Set<string>([rootID])
  if (included) {
    const pending = [rootID!]
    while (pending.length) {
      for (const id of children.get(pending.pop()!) ?? []) {
        if (included.has(id)) continue
        included.add(id)
        pending.push(id)
      }
    }
  }
  return rows.reduce<Usage>(
    (sum, row) => {
      if (since !== undefined && row.time.updated < since) return sum
      if (included && !included.has(row.id)) return sum
      const tokens = row.tokens
      return {
        cost: sum.cost + (row.cost ?? 0),
        tokens: sum.tokens + (tokens?.input ?? 0) + (tokens?.output ?? 0) + (tokens?.reasoning ?? 0),
      }
    },
    { cost: 0, tokens: 0 },
  )
}

/**
 * One effective budget from every config document. A document can only tighten a limit: the lowest value of each
 * limit wins, so a project file can never raise what the user's own config sets.
 */
export function effective(entries: readonly Entry[]): ConfigBudget.Info | undefined {
  const limits: Record<string, number> = {}
  const tokens: Record<string, number> = {}
  let found = false
  const tighten = (target: Record<string, number>, key: string, value: number | undefined) => {
    if (value === undefined) return
    found = true
    target[key] = target[key] === undefined ? value : Math.min(target[key], value)
  }
  for (const entry of entries) {
    if (entry.type !== "document" || !entry.info.budget) continue
    const budget = entry.info.budget
    for (const kind of ["session", "daily", "monthly"] as const) tighten(limits, kind, budget[kind])
    for (const kind of ["session", "daily", "monthly"] as const) tighten(tokens, kind, budget.tokens?.[kind])
  }
  if (!found) return undefined
  const result: Record<string, unknown> = { ...limits }
  if (Object.keys(tokens).length > 0) result.tokens = tokens
  return result as ConfigBudget.Info
}

function setting(check: Check) {
  return `budget.${check.unit === "tokens" ? "tokens." : ""}${check.kind}`
}

function amount(check: Check, value: number) {
  return check.unit === "cost" ? dollars(value) : `${value.toLocaleString()} tokens`
}

function dollars(value: number) {
  return `$${value.toFixed(value < 1 ? 4 : 2)}`
}

function label(kind: LimitKind) {
  return kind[0]!.toUpperCase() + kind.slice(1)
}

/** Pure decision: refuses at 100 percent of any limit, warns once per limit at 80 percent. */
export function evaluate(input: {
  config?: ConfigBudget.Info
  session: Usage
  daily: Usage
  monthly: Usage
  warned: Set<string>
}): Decision {
  const checks: Check[] = []
  for (const kind of ["session", "daily", "monthly"] as const) {
    const dollarLimit = input.config?.[kind]
    if (dollarLimit !== undefined) checks.push({ kind, unit: "cost", limit: dollarLimit, used: input[kind].cost })
    const tokenLimit = input.config?.tokens?.[kind]
    if (tokenLimit !== undefined) checks.push({ kind, unit: "tokens", limit: tokenLimit, used: input[kind].tokens })
  }

  const exceeded = checks.find((check) => check.used >= check.limit)
  if (exceeded) {
    return {
      allowed: false,
      exceeded: `${label(exceeded.kind)} budget of ${amount(exceeded, exceeded.limit)} reached (${amount(exceeded, exceeded.used)} used). Raise ${setting(exceeded)} in your config to continue.`,
      usage: input.session,
    }
  }

  const warnings: string[] = []
  for (const check of checks) {
    if (check.limit <= 0 || check.used < check.limit * 0.8) continue
    const key = `${check.kind}:${check.unit}`
    if (input.warned.has(key)) continue
    input.warned.add(key)
    warnings.push(
      `${label(check.kind)} budget is at 80% (${amount(check, check.used)} of ${amount(check, check.limit)} used). Raise ${setting(check)} in your config if needed.`,
    )
  }
  return { allowed: true, warning: warnings.join(" ") || undefined, usage: input.session }
}

export interface Interface {
  /** Checks the spending limits before a turn step. Warnings are returned once per limit and session. */
  readonly check: (sessionID: string) => Effect.Effect<Decision>
  /** Whether a limit already refuses the session. Records no warning, so the next check still returns it. */
  readonly refused: (sessionID: string) => Effect.Effect<boolean>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Budget") {}

export const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const database = yield* Database.Service
    const warned = new Map<string, Set<string>>()
    const decide = Effect.fn("Budget.decide")(function* (sessionID: string, warnings: Set<string>) {
      const budget = effective(yield* config.entries())
      if (!budget) return { allowed: true, usage: { cost: 0, tokens: 0 } } satisfies Decision
      const rows = yield* database.db
        .select({
          id: SessionTable.id,
          parentID: SessionTable.parent_id,
          cost: SessionTable.cost,
          tokens: {
            input: SessionTable.tokens_input,
            output: SessionTable.tokens_output,
            reasoning: SessionTable.tokens_reasoning,
          },
          time: { created: SessionTable.time_created, updated: SessionTable.time_updated },
        })
        .from(SessionTable)
        .all()
        .pipe(Effect.orDie)
      const now = Date.now()
      return evaluate({
        config: budget,
        session: usageTotals(rows as UsageRow[], undefined, sessionID),
        daily: usageTotals(rows as UsageRow[], startOfDay(now)),
        monthly: usageTotals(rows as UsageRow[], startOfMonth(now)),
        warned: warnings,
      })
    })
    const check = Effect.fn("Budget.check")(function* (sessionID: string) {
      const sessionWarnings = warned.get(sessionID) ?? new Set<string>()
      warned.set(sessionID, sessionWarnings)
      return yield* decide(sessionID, sessionWarnings)
    })
    const refused = Effect.fn("Budget.refused")(function* (sessionID: string) {
      return !(yield* decide(sessionID, new Set<string>())).allowed
    })
    return { check, refused }
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Config.node, Database.node],
})
