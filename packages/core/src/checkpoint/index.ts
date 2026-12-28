export * as Checkpoint from "./index.js"

import { makeLocationNode } from "@yukioshi/util/effect/app-node"
import { Cause, Context, Effect, Layer } from "effect"
import { Config } from "../config.js"
import { Location } from "../location.js"
import {
  autoCommitTurn,
  beginTurn,
  createCheckpoint,
  listCheckpoints,
  pruneCheckpoints,
  restoreCheckpoint,
  showCheckpoint,
  undoLastTurn,
  type CheckpointCreated,
  type CheckpointInfo,
} from "./git.js"

export type { CheckpointCreated, CheckpointInfo } from "./git.js"

export interface Interface {
  readonly begin: (input: { sessionID: string }) => Effect.Effect<void>
  readonly create: (input: { sessionID: string; prompt: string }) => Effect.Effect<CheckpointCreated | undefined>
  readonly list: (sessionID?: string) => Effect.Effect<CheckpointInfo[], Error>
  readonly show: (id: string) => Effect.Effect<string, Error>
  readonly restore: (input: { id: string; yes?: boolean; sessionID: string }) => Effect.Effect<string, Error>
  readonly undo: (input: { sessionID?: string }) => Effect.Effect<
    { root: string; checkpoint: string; sessionID: string; droppedCommit: boolean },
    Error
  >
  readonly prune: (olderThanMs: number) => Effect.Effect<number, Error>
}

export class Service extends Context.Service<Service, Interface>()("@yukioshi/Checkpoint") {}

export const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const config = yield* Config.Service
    const location = yield* Location.Service
    const settings = Effect.map(config.entries(), (entries) => ({
      enabled:
        Config.latest(entries, "checkpoints")?.enabled === true || Config.latest(entries, "git")?.auto_commit === true,
      autoCommit: Config.latest(entries, "git")?.auto_commit === true,
    }))
    const run = <A>(fn: () => A) =>
      Effect.try({
        try: fn,
        catch: (error) => (error instanceof Error ? error : new Error(String(error))),
      })
    // A checkpoint records a turn; it must never fail the turn. A skipped one says why in the log.
    const recordOrSkip = <A>(effect: Effect.Effect<A, Error>) =>
      effect.pipe(
        Effect.catchCause((cause) =>
          Effect.logWarning("checkpoint skipped", { error: Cause.squash(cause) }).pipe(Effect.as(undefined)),
        ),
      )
    const directory = location.directory
    return {
      begin: (input) =>
        Effect.gen(function* () {
          if (!(yield* settings).enabled) return
          yield* recordOrSkip(run(() => beginTurn({ directory, ...input })))
        }),
      create: (input) =>
        Effect.gen(function* () {
          const current = yield* settings
          if (!current.enabled) return undefined
          const created = yield* recordOrSkip(run(() => createCheckpoint({ directory, ...input })))
          if (!created || !current.autoCommit) return created
          yield* recordOrSkip(
            run(() => autoCommitTurn({ directory, checkpointID: created.id, prompt: input.prompt })),
          )
          return created
        }),
      list: (sessionID) => run(() => listCheckpoints(directory, sessionID)),
      show: (id) => run(() => showCheckpoint(directory, id)),
      restore: (input) => run(() => restoreCheckpoint({ directory, ...input })),
      undo: (input) => run(() => undoLastTurn({ directory, ...input })),
      prune: (olderThanMs) => run(() => pruneCheckpoints(directory, olderThanMs)),
    } satisfies Interface
  }),
)

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [Config.node, Location.node],
})
