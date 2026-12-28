import { describe, expect } from "bun:test"
import { execFileSync } from "node:child_process"
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect, Layer } from "effect"
import { AppNodeBuilder } from "@yukioshi/core/effect/app-node-builder"
import { LayerNode } from "@yukioshi/util/effect/layer-node"
import { Bus } from "@yukioshi/core/bus"
import { Checkpoint } from "@yukioshi/core/checkpoint/index"
import { Config } from "@yukioshi/core/config"
import { Database } from "@yukioshi/core/database/database"
import type { Instance } from "@yukioshi/core/instance"
import { Instance as InstanceService } from "@yukioshi/core/instance/service"
import { Job } from "@yukioshi/core/job"
import { KV } from "@yukioshi/core/kv"
import { Location } from "@yukioshi/core/location"
import { LocationServiceMap } from "@yukioshi/core/location-service-map"
import { Project } from "@yukioshi/core/project"
import { ProjectTable } from "@yukioshi/core/project/sql"
import { AbsolutePath } from "@yukioshi/core/schema"
import { Session } from "@yukioshi/core/session"
import { SessionExecution } from "@yukioshi/core/session/execution"
import { SessionInbox } from "@yukioshi/core/session/inbox"
import { SessionRunner } from "@yukioshi/core/session/runner/index"
import { SessionTable } from "@yukioshi/core/session/sql"
import { SessionStore } from "@yukioshi/core/session/store"
import { ConfigCheckpoints } from "@yukioshi/schema/config/checkpoints"
import { Document, Info } from "@yukioshi/schema/config"
import { location } from "./fixture/location"
import { makeLocationServiceMap } from "./fixture/location-service-map"
import { testEffect } from "./lib/effect"

// Directory of each session's repository, read by the turn's runner when it changes a file.
const repositories = new Map<string, string>()
// Checkpoint settings the project's config carries for the turns of a test.
let settings: Info | undefined

const it = testEffect(
  AppNodeBuilder.build(
    LayerNode.group([
      Database.node,
      Bus.node,
      SessionStore.node,
      SessionInbox.node,
      Job.node,
      KV.node,
      InstanceService.node,
      SessionExecution.node,
      Session.node,
    ]),
    [
      LocationServiceMap.node.replace(
        Layer.effect(
          LocationServiceMap.Service,
          makeLocationServiceMap((ref: Location.Ref) => {
          // A turn runs in the project's services: its own checkpoint service, config and location.
          const runner = Layer.succeed(
            SessionRunner.Service,
            SessionRunner.Service.of({
              drain: (input) =>
                Effect.sync(() => {
                  const directory = repositories.get(input.sessionID)
                  if (directory) writeFileSync(path.join(directory, "file.txt"), `changed by ${input.sessionID}`)
                }).pipe(Effect.as(SessionRunner.DrainResult.Complete())),
            }),
          )
          const config = Config.testLayer(settings ? [new Document({ type: "document", info: settings })] : [])
          return Layer.mergeAll(
            runner,
            Checkpoint.layer.pipe(
              Layer.provide(
                Layer.mergeAll(config, Layer.succeed(Location.Service, Location.Service.of(location(ref)))),
              ),
            ),
          ) as unknown as Layer.Layer<Instance.Services, Instance.Error>
          }),
        ),
      ),
    ],
  ),
)

function git(cwd: string, ...args: string[]) {
  return execFileSync("git", args, { cwd, encoding: "utf8" }).trim()
}

function repository(name: string) {
  const directory = mkdtempSync(path.join(tmpdir(), `yukioshi-turn-${name}-`))
  git(directory, "init", "-q")
  git(directory, "config", "user.name", "Test")
  git(directory, "config", "user.email", "test@example.invalid")
  writeFileSync(path.join(directory, "file.txt"), "before")
  git(directory, "add", ".")
  git(directory, "commit", "-qm", "initial")
  return directory
}

const checkpointRefs = (directory: string) => git(directory, "for-each-ref", "refs/yukioshi/checkpoints")

describe("a turn and its checkpoint", () => {
  it.effect("makes a checkpoint of the turn's changes when checkpoints are on", () =>
    Effect.gen(function* () {
      const id = Session.ID.make("ses_turn_on")
      const directory = repository("on")
      repositories.set(id, directory)
      settings = new Info({ checkpoints: new ConfigCheckpoints.Info({ enabled: true }) })
      const database = yield* Database.Service
      yield* seedSession(database, id, directory)

      const execution = yield* SessionExecution.Service
      yield* execution.resume(id)
      yield* execution.awaitIdle(id)

      expect(readFileSync(path.join(directory, "file.txt"), "utf8")).toBe(`changed by ${id}`)
      expect(git(directory, "rev-parse", "--verify", `refs/yukioshi/checkpoints/${id}`)).toMatch(/^[0-9a-f]{40}$/)
    }),
  )

  it.effect("makes no checkpoint when checkpoints are off", () =>
    Effect.gen(function* () {
      const id = Session.ID.make("ses_turn_off")
      const directory = repository("off")
      repositories.set(id, directory)
      settings = undefined
      const database = yield* Database.Service
      yield* seedSession(database, id, directory)

      const execution = yield* SessionExecution.Service
      yield* execution.resume(id)
      yield* execution.awaitIdle(id)

      // The turn ran, so the empty ref list is the checkpoint service's doing and not a turn that never happened.
      expect(readFileSync(path.join(directory, "file.txt"), "utf8")).toBe(`changed by ${id}`)
      expect(checkpointRefs(directory)).toBe("")
    }),
  )
})

function seedSession(database: Database.Service["Service"], id: Session.ID, directory: string) {
  return Effect.gen(function* () {
    yield* database.db
      .insert(ProjectTable)
      .values({ id: Project.ID.global, worktree: AbsolutePath.make(directory), sandboxes: [] })
      .onConflictDoNothing()
      .run()
      .pipe(Effect.orDie)
    yield* database.db
      .insert(SessionTable)
      .values({
        id,
        project_id: Project.ID.global,
        slug: id,
        directory,
        title: id,
        version: "test",
      })
      .run()
      .pipe(Effect.orDie)
  })
}
