export * as JobStored from "./stored.js"

import { existsSync } from "node:fs"
import { Effect } from "effect"
import { AppNodeBuilder } from "../effect/app-node-builder.js"
import { PersistentPty } from "../persistent-pty.js"
import { SessionOwner } from "../session/owner.js"

/** What `tasks` shows when no server runs: read straight from the database, which nothing here writes. */

export type Task = {
  readonly id: string
  readonly sessionID: string
  readonly kind: string
  /** "lost": the process that ran it is gone. "unknown": a row from before jobs named their process. */
  readonly status: string
  readonly started: number
  readonly label: string
}

export type SessionRow = {
  readonly sessionID: string
  readonly directory: string
  readonly title: string
  readonly state: "running" | "idle"
  readonly updated: number
}

type Row = Record<string, unknown>

async function query(file: string) {
  if (process.versions.bun) {
    const { Database } = await import("bun:sqlite")
    const db = new Database(file, { readonly: true })
    return {
      all: (sql: string, ...params: string[]) => db.prepare(sql).all(...params) as Row[],
      close: () => db.close(),
    }
  }
  const { DatabaseSync } = await import("node:sqlite")
  const db = new DatabaseSync(file, { readOnly: true })
  return {
    all: (sql: string, ...params: string[]) => db.prepare(sql).all(...params) as Row[],
    close: () => db.close(),
  }
}

async function read<A>(file: string, empty: A, use: (db: Awaited<ReturnType<typeof query>>) => A) {
  if (!existsSync(file)) return empty
  const db = await query(file)
  try {
    return use(db)
  } finally {
    db.close()
  }
}

const owner = (value: unknown) => (typeof value === "string" ? value : null)

/** The newest root session of this folder or of a folder above it. */
export const latestSession = (file: string, directory: string) =>
  read(file, undefined, (db) => {
    const rows = db.all(
      "SELECT id, directory FROM session_v2 WHERE parent_id IS NULL AND time_archived IS NULL ORDER BY time_updated DESC",
    )
    const found = rows.find((row) => {
      const root = String(row.directory)
      return directory === root || directory.startsWith(root.replace(/[/\\]?$/, "/"))
    })
    return found ? String(found.id) : undefined
  })

/**
 * The jobs of a session and its subagents. `running` holds the shell ids the process daemon still
 * runs: those outlive the server that started them.
 */
export const tasks = (file: string, sessionID: string, running: ReadonlySet<string>) =>
  read(file, [] as Task[], (db) =>
    db
      .all(
        `WITH RECURSIVE tree(id) AS (
           SELECT ?
           UNION
           SELECT child.id FROM session_v2 AS child JOIN tree ON child.parent_id = tree.id
         )
         SELECT * FROM job WHERE session_id IN (SELECT id FROM tree) ORDER BY time_created`,
        sessionID,
      )
      .map((row): Task => {
        const recovery = JSON.parse(String(row.recovery)) as { shellID?: string; command?: string }
        const by = owner(row.owner)
        const status = (() => {
          if (row.status !== "running") return String(row.status)
          if (recovery.shellID !== undefined && running.has(recovery.shellID)) return "running"
          if (by === null) return "unknown"
          return SessionOwner.alive(by) ? "running" : "lost"
        })()
        return {
          id: String(row.id),
          sessionID: String(row.session_id),
          kind: String(row.kind),
          status,
          started: Number(row.time_created),
          label: recovery.command ?? String(row.title ?? row.kind),
        }
      }),
  )

/** Every session of the user, newest first. */
export const sessions = (file: string) =>
  read(file, [] as SessionRow[], (db) =>
    db.all("SELECT * FROM session_v2 WHERE time_archived IS NULL ORDER BY time_updated DESC").map((row): SessionRow => {
      const by = owner(row.claim_owner)
      return {
        sessionID: String(row.id),
        directory: String(row.directory),
        title: String(row.title ?? ""),
        state: by !== null && SessionOwner.alive(by) ? "running" : "idle",
        updated: Number(row.time_updated),
      }
    }),
  )

/** The shells the process daemon still runs. Asking never starts the daemon. */
export const daemonShells = Effect.suspend(() =>
  PersistentPty.available
    ? PersistentPty.Service.use((pty) => pty.listPipes()).pipe(
        Effect.map(
          (pipes) =>
            new Set(
              pipes.flatMap((pipe) =>
                pipe.lifecycle.status === "running" && typeof pipe.metadata.id === "string" ? [pipe.metadata.id] : [],
              ),
            ),
        ),
        Effect.provide(AppNodeBuilder.build(PersistentPty.node)),
        Effect.orElseSucceed(() => new Set<string>()),
      )
    : Effect.succeed(new Set<string>()),
)
