export * as SessionTakeover from "./takeover.js"

import { eq, sql } from "drizzle-orm"
import { Effect } from "effect"
import type { Bus } from "../bus.js"
import type { Database } from "../database/database.js"
import { ClosedError } from "./error.js"
import { SessionEvent } from "./event.js"
import { SessionHistory } from "./history.js"
import { SessionOwner } from "./owner.js"
import type { SessionSchema } from "./schema.js"
import { SessionTable } from "./sql.js"

/**
 * Reserves a Session for this process before anything is written to it. Fails while another living
 * process runs it. The turn of a dead one is closed as aborted and not resumed.
 */
export const acquire = Effect.fn("SessionTakeover.acquire")(function* (
  db: Database.Interface["db"],
  bus: Bus.Interface,
  sessionID: SessionSchema.ID,
) {
  const row = yield* SessionOwner.read(db, sessionID)
  if (!row || row.owner === SessionOwner.current()) return
  if (SessionOwner.heldByOther(row.owner))
    return yield* new ClosedError({ sessionID, inUseBy: SessionOwner.pid(row.owner) })
  // Lost the race for it: look again, the winner is alive.
  if (!(yield* SessionOwner.swap(db, sessionID, row.owner))) {
    const winner = (yield* SessionOwner.read(db, sessionID))?.owner ?? null
    if (SessionOwner.heldByOther(winner))
      return yield* new ClosedError({ sessionID, inUseBy: SessionOwner.pid(winner) })
    return
  }
  // A claim without an owner is left to run as before.
  if (row.owner === null || row.claimed === null) return
  // A history that cannot be decoded is a broken database, not something a caller of prompt can handle.
  for (const message of yield* SessionHistory.incompleteAssistants(db, sessionID).pipe(Effect.orDie)) {
    if (message.type !== "assistant") continue
    for (const tool of message.content) {
      if (tool.type !== "tool" || (tool.state.status !== "streaming" && tool.state.status !== "running")) continue
      yield* bus.publish(SessionEvent.Tool.Failed, {
        sessionID,
        assistantMessageID: message.id,
        id: tool.id,
        error: { type: "aborted", message: `Tool execution interrupted: ${tool.name}` },
        executed: tool.executed === true,
      })
    }
    yield* bus.publish(SessionEvent.Step.Failed, {
      sessionID,
      assistantMessageID: message.id,
      error: { type: "aborted", message: "Step interrupted" },
    })
  }
  yield* bus.publish(
    SessionEvent.Execution.Interrupted,
    { sessionID, reason: "superseded" },
    {
      commit: () =>
        db
          .update(SessionTable)
          .set({ time_suspended: null, resume_attempts: 0, time_updated: sql`${SessionTable.time_updated}` })
          .where(eq(SessionTable.id, sessionID))
          .run()
          .pipe(Effect.orDie, Effect.asVoid),
    },
  )
})
