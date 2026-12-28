export * as SessionTurnLimit from "./turn-limit.js"

import { and, desc, eq, gt, inArray, sql } from "drizzle-orm"
import { Effect } from "effect"
import type { Database } from "../database/database.js"
import type { SessionSchema } from "./schema.js"
import { SessionMessageTable, SessionTable } from "./sql.js"

/** Session metadata key of `run --max-turns`: the limit, and the last message there was before the run. */
export const KEY = "turnLimit"

/**
 * The limit that the next model step would break, or undefined. It is checked where the steps are recorded, so a
 * client that reacts late cannot let one more run. It holds for what follows `after` until a second user message:
 * a later prompt of the same Session is not limited by an earlier run.
 */
export const reached = Effect.fn("SessionTurnLimit.reached")(function* (
  db: Database.Interface["db"],
  sessionID: SessionSchema.ID,
  metadata: Readonly<Record<string, unknown>> | undefined,
) {
  const value = metadata?.[KEY]
  if (typeof value !== "object" || value === null) return undefined
  const { limit, after } = value as { limit?: unknown; after?: unknown }
  if (typeof limit !== "number" || typeof after !== "string") return undefined
  const rows = yield* db
    .select({
      id: SessionMessageTable.id,
      seq: SessionMessageTable.seq,
      type: SessionMessageTable.type,
      finish: sql<string | null>`json_extract(${SessionMessageTable.data}, '$.finish')`,
    })
    .from(SessionMessageTable)
    .where(
      and(
        eq(SessionMessageTable.session_id, sessionID),
        inArray(SessionMessageTable.type, ["user", "assistant"]),
        gt(
          SessionMessageTable.seq,
          sql`coalesce((select seq from session_message where id = ${after}), ${after === "" ? -1 : Number.MAX_SAFE_INTEGER})`,
        ),
      ),
    )
    .orderBy(desc(SessionMessageTable.seq))
    .all()
    .pipe(Effect.orDie)
  if (rows.filter((row) => row.type === "user").length > 1) return undefined
  const steps = rows.filter((row) => row.type === "assistant" && row.finish !== null && row.finish !== "error")
  return steps.length >= limit ? limit : undefined
})

/** Session metadata key of `run --max-cost`: the dollars, and the last message there was before the run. */
export const COST_KEY = "costLimit"

/**
 * The limit of `run --max-cost` that the replies have used up, or undefined. It counts what follows `after` in the
 * Session that carries the limit and in all subagent Sessions below it, so a subagent is held to it too. As with the
 * turns, a second user message in that Session ends it.
 */
export const costReached = Effect.fn("SessionTurnLimit.costReached")(function* (
  db: Database.Interface["db"],
  sessionID: SessionSchema.ID,
) {
  const owner = yield* Effect.gen(function* () {
    let id: SessionSchema.ID | null = sessionID
    while (id) {
      const row: { parent: SessionSchema.ID | null; metadata: Record<string, unknown> | null } | undefined = yield* db
        .select({ parent: SessionTable.parent_id, metadata: SessionTable.metadata })
        .from(SessionTable)
        .where(eq(SessionTable.id, id))
        .get()
        .pipe(Effect.orDie)
      const value = row?.metadata?.[COST_KEY]
      if (typeof value === "object" && value !== null) {
        const { limit, after } = value as { limit?: unknown; after?: unknown }
        if (typeof limit === "number" && typeof after === "string") return { id, limit, after }
      }
      id = row?.parent ?? null
    }
    return undefined
  })
  if (!owner) return undefined
  // The server's own times: those of the client's clock would not compare.
  const start =
    owner.after === ""
      ? { seq: -1, time: 0 }
      : yield* db
          .select({ seq: SessionMessageTable.seq, time: SessionMessageTable.time_created })
          .from(SessionMessageTable)
          .where(eq(SessionMessageTable.id, sql`${owner.after}`))
          .get()
          .pipe(Effect.orDie)
  if (!start) return undefined
  const users = yield* db
    .select({ id: SessionMessageTable.id })
    .from(SessionMessageTable)
    .where(
      and(
        eq(SessionMessageTable.session_id, owner.id),
        eq(SessionMessageTable.type, "user"),
        gt(SessionMessageTable.seq, start.seq),
      ),
    )
    .all()
    .pipe(Effect.orDie)
  if (users.length > 1) return undefined
  const total = yield* db
    .get<{ cost: number }>(
      sql`with recursive tree(id) as (
            select ${owner.id}
            union select child.id from ${SessionTable} child join tree on child.parent_id = tree.id
          )
          select coalesce(sum(json_extract(data, '$.cost')), 0) as cost from ${SessionMessageTable}
          where type = 'assistant' and session_id in (select id from tree)
            and case when session_id = ${owner.id} then seq > ${start.seq} else time_created >= ${start.time} end`,
    )
    .pipe(Effect.orDie)
  return (total?.cost ?? 0) >= owner.limit ? owner.limit : undefined
})
