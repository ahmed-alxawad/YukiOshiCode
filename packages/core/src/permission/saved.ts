export * as PermissionSaved from "./saved.js"

import { eq } from "drizzle-orm"
import { Context, DateTime, Effect, Layer, Schema } from "effect"
import type { Project } from "@yukioshi/schema/project"
import { Database } from "../database/database.js"
import { isUniqueViolation } from "../database/errors.js"
import { makeGlobalNode } from "@yukioshi/util/effect/app-node"
import { Global } from "@yukioshi/util/global"
import { PermissionTable } from "./sql.js"
import { PermissionSaved } from "@yukioshi/schema/permission-saved"

export const ID = PermissionSaved.ID
export type ID = typeof ID.Type

export const Info = PermissionSaved.Info
export type Info = typeof Info.Type

/**
 * Patterns that an "Allow always" answer must never save, because they would allow far more than the one call shown:
 * a shell pattern with only wildcards (`*`, `* *`), or a bare interpreter, shell, sudo or session-CLI wildcard (`bash *`,
 * `sh -c *`, `sudo *`, `yukioshi *`), and for external directories the whole filesystem, a drive or the home directory
 * (`*`, `/*`, `~/*`). The call itself is still allowed once. Other actions keep their tool-wide `*` save, which is what
 * the tool saves today, e.g. `edit` or a web fetch.
 */
export function broad(action: string, pattern: string): boolean {
  if (action === "shell") return broadShell(pattern)
  if (action === "external_directory") return broadDirectory(pattern)
  return false
}

/** The patterns of `save` that may be remembered for `action`. */
export function narrow(action: string, save: readonly string[]): string[] {
  return save.filter((pattern) => !broad(action, pattern))
}

const wildcardOnly = (word: string) => /^[*?]+$/.test(word)

// Shells, interpreters, privilege wrappers and the session CLI: a wildcard for the program they run allows any command.
// Versioned interpreters (`python3.12`) count too. `cmd /c` and `cmd.exe` are cmd.
const RUNS_COMMANDS =
  /^(?:sh|bash|zsh|dash|ksh|fish|pwsh|powershell|cmd|eval|env|sudo|doas|su|yukioshi|opencode|npx|bunx|pnpx|uvx|bun|deno|(?:python|pypy|perl|ruby|php|node|nodejs|lua)[\d.]*)$/i
// Wrappers that run the command they are given. A wildcard after them allows any command, as the shells do.
const WRAPPERS = new Set([
  "nohup", "xargs", "timeout", "setsid", "exec", "command", "stdbuf", "unbuffer", "nice", "ionice", "time",
])
// Timing and niceness wrappers (`time *`, `nice *`) stay saveable, as the wrapper approvals in the shell scanner need.
const TIMING = new Set(["nice", "ionice", "time"])

function broadShell(pattern: string) {
  const words = pattern.trim().split(/\s+/)
  if (words.every(wildcardOnly)) return true
  return broadCommand(words)
}

const commandName = (word: string) => word.replace(/^.*[\\/]/, "").replace(/\.exe$/i, "").toLowerCase()

// Options, `NAME=value` assignments and, for wrappers, counts such as `timeout 5` come before the command they run.
const leadingOptions = (word: string) => word.startsWith("-") || /^\/[A-Za-z]$/.test(word) || /^[A-Za-z_]\w*=/.test(word)
const leadingWrapperArg = (word: string) => leadingOptions(word) || /^[\d.]+[smhd]?$/.test(word)
const skipWhile = (words: readonly string[], skip: (word: string) => boolean) => {
  let index = 0
  while (index < words.length && skip(words[index]!)) index++
  return words.slice(index)
}

/** True when the command the words start with is a broad save: a wildcard for what it runs, directly or through a wrapper. */
function broadCommand(words: readonly string[]): boolean {
  const [first, ...rest] = words
  if (first === undefined) return false
  const head = commandName(first)
  if (WRAPPERS.has(head)) {
    const inner = skipWhile(rest, leadingWrapperArg)
    if (inner.length === 0) return false
    if (inner.every(wildcardOnly)) return !TIMING.has(head)
    return broadCommand(inner)
  }
  if (!RUNS_COMMANDS.test(head)) return false
  // Options may come first (`sh -c *`); the operand after them is the program or script run.
  const inner = skipWhile(rest, leadingOptions)
  if (inner.length === 0) return false
  return /[*?]/.test(inner[0]!) || broadCommand(inner)
}

function broadDirectory(pattern: string) {
  if (wildcardOnly(pattern)) return true
  // `/*`, `/`, `C:\*`, `~/*` and the home directory itself, with or without the trailing `/*`.
  const base = pattern.replace(/[\\/]\*$/, "").replace(/[\\/]+$/, "")
  if (base === "" || /^[A-Za-z]:$/.test(base) || base === "~") return true
  const home = Global.Path.home.replace(/[\\/]+$/, "")
  return home !== "" && base === home
}

export interface ListInput {
  readonly projectID?: Project.ID
}

export interface AddInput {
  readonly projectID: Project.ID
  readonly action: string
  readonly resources: readonly string[]
}

export interface UpdateInput {
  readonly id: ID
  readonly action?: string
  readonly resource?: string
}

export class NotFoundError extends Schema.TaggedError<NotFoundError>()("PermissionSaved.NotFoundError", {
  id: ID,
}) {}

export class ConflictError extends Schema.TaggedError<ConflictError>()("PermissionSaved.ConflictError", {
  id: ID,
  action: Schema.String,
  resource: Schema.String,
}) {}

export interface Interface {
  readonly list: (input?: ListInput) => Effect.Effect<ReadonlyArray<Info>>
  readonly add: (input: AddInput) => Effect.Effect<void>
  readonly update: (input: UpdateInput) => Effect.Effect<Info, NotFoundError | ConflictError>
  readonly remove: (id: ID) => Effect.Effect<void>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/PermissionSaved") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const db = (yield* Database.Service).db

    const list = Effect.fnUntraced(function* (input?: ListInput) {
      const rows = yield* db
        .select()
        .from(PermissionTable)
        .where(input?.projectID ? eq(PermissionTable.project_id, input.projectID) : undefined)
        .all()
        .pipe(Effect.orDie)
      return rows.map(info)
    })

    const add = Effect.fn("PermissionSaved.add")(function* (input: AddInput) {
      if (!input.resources.length) return
      yield* db
        .insert(PermissionTable)
        .values(
          input.resources.map((resource) => ({
            id: ID.create(),
            project_id: input.projectID,
            action: input.action,
            resource,
          })),
        )
        .onConflictDoNothing()
        .run()
        .pipe(Effect.orDie)
    })

    const update = Effect.fn("PermissionSaved.update")(function* (input: UpdateInput) {
      const current = yield* db
        .select()
        .from(PermissionTable)
        .where(eq(PermissionTable.id, input.id))
        .get()
        .pipe(Effect.orDie)
      if (!current) return yield* new NotFoundError({ id: input.id })
      const action = input.action ?? current.action
      const resource = input.resource ?? current.resource
      // The unique index rejects an edit that duplicates another saved permission in the project.
      const updated = yield* db
        .update(PermissionTable)
        .set({ action, resource })
        .where(eq(PermissionTable.id, input.id))
        .returning()
        .get()
        .pipe(
          Effect.catchIf(isUniqueViolation, () => new ConflictError({ id: input.id, action, resource })),
          Effect.catchTag("EffectDrizzleQueryError", (error) => Effect.die(error)),
        )
      if (!updated) return yield* new NotFoundError({ id: input.id })
      return info(updated)
    })

    const remove = Effect.fn("PermissionSaved.remove")(function* (id: ID) {
      yield* db.delete(PermissionTable).where(eq(PermissionTable.id, id)).run().pipe(Effect.orDie)
    })

    return Service.of({ list, add, update, remove })
  }),
)

const info = (row: typeof PermissionTable.$inferSelect): Info => ({
  id: row.id,
  projectID: row.project_id,
  action: row.action,
  resource: row.resource,
  time: {
    created: DateTime.makeUnsafe(row.time_created),
    updated: DateTime.makeUnsafe(row.time_updated),
  },
})

export const node = makeGlobalNode({ service: Service, layer, deps: [Database.node] })
