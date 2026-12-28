import type { PermissionApi } from "@yukioshi/client/promise/api"
import type { Agent } from "@yukioshi/schema/agent"
import type { Permission } from "@yukioshi/schema/permission"
import type { Session } from "@yukioshi/schema/session"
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

export type PermissionDomain = Pick<PermissionApi, "list" | "get" | "reply"> & {
  readonly hook: Hooks<PermissionHooks>
  /**
   * Evaluates the session's permission rules and, when approval is required, prompts the user and
   * waits for the reply. Resolves when allowed. A deny rule or a rejection with feedback rejects with
   * a `Tool.Error` carrying the reason. A plain rejection rejects with an error that ends the current
   * step; rethrow it rather than returning it as tool output.
   */
  readonly assert: (input: typeof AssertInput.Encoded) => Promise<void>
}
