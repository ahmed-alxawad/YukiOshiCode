import type { PermissionApi } from "@yukioshi/client/effect/api"
import type { Agent } from "@yukioshi/schema/agent"
import type { Permission } from "@yukioshi/schema/permission"
import type { Session } from "@yukioshi/schema/session"
import type { Tool } from "@yukioshi/schema/tool"
import type { Effect } from "effect"
import type { AssertInput } from "../permission.js"
import type { Hooks } from "./registration.js"

export interface PermissionEvaluation {
  readonly sessionID: Session.ID
  readonly agent?: Agent.ID
  readonly action: string
  readonly resources: ReadonlyArray<string>
  readonly metadata?: Record<string, unknown>
  readonly source?: Permission.Source
  effect: Permission.Effect
  message?: string
}

/** A request that permission mode `review` holds back until a hook answers. `ask` leaves it to a person. */
export interface PermissionReview {
  readonly sessionID: Session.ID
  readonly agent?: Agent.ID
  readonly action: string
  readonly resources: ReadonlyArray<string>
  readonly metadata?: Record<string, unknown>
  verdict: "allow" | "deny" | "ask"
  reason: string
}

export interface PermissionHooks {
  readonly evaluate: PermissionEvaluation
  readonly review: PermissionReview
}

export type PermissionDomain = Pick<PermissionApi<unknown>, "list" | "get" | "reply"> & {
  readonly hook: Hooks<PermissionHooks>
  /**
   * Evaluates the session's permission rules and, when approval is required, prompts the user and
   * waits for the reply. Succeeds when allowed. A deny rule or a rejection with feedback fails with a
   * `Tool.Error` carrying the reason; a plain rejection ends the current step.
   */
  readonly assert: (input: AssertInput) => Effect.Effect<void, Tool.Error>
}
