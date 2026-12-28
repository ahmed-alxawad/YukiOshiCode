export * as Outside from "./outside.js"

import { ToolFailure } from "@yukioshi/ai/effect"
import { Effect } from "effect"
import type { Permission } from "../permission.js"
import type { SessionSchema } from "../session/schema.js"

/** Fails the tool call when the calling session may not reach `target`, or start something new without one. */
function ensure(permission: Permission.Interface, sessionID: SessionSchema.ID, target?: SessionSchema.ID) {
  return permission
    .outside({ sessionID, target })
    .pipe(Effect.flatMap((refusal) => (refusal ? Effect.fail(new ToolFailure({ message: refusal })) : Effect.void)))
}

export { ensure as require }
