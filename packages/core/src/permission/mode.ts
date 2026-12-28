export * as PermissionMode from "./mode.js"

import type { Permission } from "@yukioshi/schema/permission"
import { Effect } from "effect"
import type { SessionSchema } from "../session/schema.js"
import { PermissionPolicy } from "./policy.js"
import { RiskClassifier } from "./risk.js"

export type Mode = Permission.Mode

export const PLAN_REFUSAL =
  "Plan mode refused this tool call: plan mode only allows read-only actions. Keep planning with read-only tools, or ask the user to leave plan mode."

/**
 * The mode that holds for a session. Read from the stored session and its ancestors on every request, so leaving a mode
 * reaches the subagents that are already running. Plan anywhere up the chain wins, then review, so a child is never
 * looser than the session that started it; otherwise the nearest stored mode counts.
 */
export const resolve = Effect.fnUntraced(function* <E, R>(
  get: (
    sessionID: SessionSchema.ID,
  ) => Effect.Effect<
    { readonly parentID?: SessionSchema.ID; readonly permissionMode?: Mode } | undefined,
    E,
    R
  >,
  sessionID: SessionSchema.ID,
) {
  const seen = new Set<SessionSchema.ID>()
  const modes: Mode[] = []
  let current: SessionSchema.ID | undefined = sessionID
  while (current && !seen.has(current)) {
    seen.add(current)
    const session: { readonly parentID?: SessionSchema.ID; readonly permissionMode?: Mode } | undefined =
      yield* get(current)
    if (session?.permissionMode) modes.push(session.permissionMode)
    current = session?.parentID
  }
  if (modes.includes("plan")) return "plan" as const
  if (modes.includes("review")) return "review" as const
  return modes[0] ?? ("manual" as const)
})

/** True for a request that only reads. A tool of an MCP server never counts, whatever its name looks like. */
export function isLowRisk(input: {
  readonly action: string
  readonly resources: ReadonlyArray<string>
  readonly metadata?: Readonly<Record<string, unknown>>
}) {
  if (input.metadata?.["mcp"] !== undefined) return false
  return RiskClassifier.classify(input.action, input.resources) === "low"
}

/** True when the mode answers a plain question with yes. Actions that only a rule naming them grants keep asking. */
export function approves(mode: Mode, action: string, lowRisk: boolean) {
  if (PermissionPolicy.explicitActions.includes(action)) return false
  if (mode === "auto-all") return true
  return mode === "auto" && lowRisk
}
