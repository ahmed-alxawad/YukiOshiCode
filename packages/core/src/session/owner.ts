export * as SessionOwner from "./owner.js"

import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { and, eq, isNotNull, isNull, sql } from "drizzle-orm"
import { Effect } from "effect"
import type { Database } from "../database/database.js"
import type { SessionSchema } from "./schema.js"
import { SessionTable } from "./sql.js"
import { childEnvironment } from "@yukioshi/util/child-env"

/**
 * Which process runs a Session: `pid:start`, stored in `claim_owner` next to the execution claim.
 * The start time keeps a reused process id from passing for the owner. A claim without an owner
 * predates this column and is "owner unknown".
 */

type DatabaseService = Database.Interface["db"]

const pinned = { time_updated: sql`${SessionTable.time_updated}` }

/** The start time of a process, or undefined where it cannot be read (then the id alone decides). */
function startTime(pid: number) {
  try {
    if (process.platform === "linux") {
      // Field 22 of stat; the command name before it may hold spaces and parentheses.
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8")
      const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ")
      // A killed process its parent has not reaped yet is dead.
      if (fields[0] === "Z" || fields[0] === "X") return "dead"
      return `${readFileSync("/proc/sys/kernel/random/boot_id", "utf8").trim()}/${fields[19]}`
    }
    if (process.platform === "win32") return undefined
    const started = execFileSync("ps", ["-o", "lstart=", "-p", String(pid)], {
      encoding: "utf8",
      env: childEnvironment({ extra: { LC_ALL: "C", TZ: "UTC" } }),
      timeout: 5000,
      stdio: ["ignore", "pipe", "ignore"],
    }).trim()
    return started || undefined
  } catch {
    return undefined
  }
}

let self: string | undefined

/** The identity of this process. */
export function current() {
  self ??= `${process.pid}:${startTime(process.pid) ?? ""}`
  return self
}

export function pid(owner: string) {
  return Number(owner.slice(0, owner.indexOf(":")))
}

export function alive(owner: string) {
  const id = pid(owner)
  if (!Number.isInteger(id) || id <= 0) return false
  try {
    process.kill(id, 0)
  } catch (error) {
    // EPERM: the process exists and belongs to someone else.
    if ((error as NodeJS.ErrnoException).code !== "EPERM") return false
  }
  const recorded = owner.slice(owner.indexOf(":") + 1)
  const now = startTime(id)
  if (now === "dead") return false
  return recorded === "" || now === undefined || now === recorded
}

/** Whether another living process runs the Session. */
export const heldByOther = (owner: string | null): owner is string =>
  owner !== null && owner !== current() && alive(owner)

export const read = (db: DatabaseService, sessionID: SessionSchema.ID) =>
  db
    .select({ owner: SessionTable.claim_owner, claimed: SessionTable.time_suspended })
    .from(SessionTable)
    .where(eq(SessionTable.id, sessionID))
    .get()
    .pipe(Effect.orDie)

/** Makes this process the owner if the owner is still `from`: one statement, so only one process wins. */
export const swap = (db: DatabaseService, sessionID: SessionSchema.ID, from: string | null) =>
  db
    .update(SessionTable)
    .set({ claim_owner: current(), ...pinned })
    .where(
      and(
        eq(SessionTable.id, sessionID),
        from === null ? isNull(SessionTable.claim_owner) : eq(SessionTable.claim_owner, from),
      ),
    )
    .returning({ id: SessionTable.id })
    .get()
    .pipe(
      Effect.orDie,
      Effect.map((row) => row !== undefined),
    )

/** Gives up a reservation that never became a turn. */
export const unreserve = (db: DatabaseService, sessionID: SessionSchema.ID) =>
  db
    .update(SessionTable)
    .set({ claim_owner: null, ...pinned })
    .where(
      and(eq(SessionTable.id, sessionID), eq(SessionTable.claim_owner, current()), isNull(SessionTable.time_suspended)),
    )
    .run()
    .pipe(Effect.orDie, Effect.asVoid)

/**
 * The managed server takes over every claim whose owner is gone before it sweeps, so a prompt that
 * arrives meanwhile does not take the turn for abandoned and close it.
 */
export const adopt = Effect.fnUntraced(function* (db: DatabaseService) {
  const rows = yield* db
    .select({ id: SessionTable.id, owner: SessionTable.claim_owner })
    .from(SessionTable)
    .where(isNotNull(SessionTable.time_suspended))
    .all()
    .pipe(Effect.orDie)
  yield* Effect.forEach(
    rows.filter((row) => !heldByOther(row.owner)),
    (row) => swap(db, row.id, row.owner),
    { discard: true },
  )
})
