// The TypeScript half of the shared-file test. Opens one database file (made up, in the test's own temporary folder),
// renames its own session in a loop for a fixed time while the Rust test does the same on another session, and prints
// one JSON line with the counts. Run only through the wrapper:
//   bun crates/database/tests/golden/session/shared.ts <file> <milliseconds> <sessionID>
import "../../../../../packages/core/test/preload.ts"
import { createRequire } from "node:module"
import path from "node:path"
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { Bus } from "../../../../../packages/core/src/bus.ts"
import { Database } from "../../../../../packages/core/src/database/database.ts"
import { SessionProjector } from "../../../../../packages/core/src/session/projector.ts"
import { SessionStore } from "../../../../../packages/core/src/session/store.ts"
import { SessionEvent } from "../../../../../packages/schema/src/session-event.ts"
import { Event } from "../../../../../packages/schema/src/event.ts"
import { Session } from "../../../../../packages/schema/src/session.ts"

const coreRequire = createRequire(path.resolve(import.meta.dir, "../../../../../packages/core/package.json"))
const { DateTime, Effect } = await import(coreRequire.resolve("effect"))

const [file, millis, sessionID] = process.argv.slice(2)
const deadline = Date.now() + Number(millis)
const layer = AppNodeBuilder.build(LayerNode.group([Database.node, Bus.node, SessionProjector.node, SessionStore.node]), [
  Bus.node.replace(Bus.configured({ persist: true })),
  Database.node.replace(Database.configured({ path: file! })),
])

const program = Effect.gen(function* () {
  const bus = yield* Bus.Service
  const store = yield* SessionStore.Service
  let renamed = 0
  let listed = 0
  let seq = 0
  let title = ""
  while (Date.now() < deadline) {
    title = `ts title ${renamed}`
    yield* bus.replay({
      id: Event.ID.create(),
      created: Date.now(),
      aggregateID: sessionID!,
      seq: seq++,
      type: `${SessionEvent.Renamed.type}.1`,
      data: { sessionID: sessionID!, title },
    } as never)
    renamed++
    if (renamed % 5 === 0) listed += (yield* store.list({ directory: "/shared/project" } as never)).length
  }
  const finished = yield* store.get(Session.ID.make(sessionID!))
  return { renamed, listed, title: finished?.title ?? null, updated: finished ? DateTime.toEpochMillis(finished.time.updated) : null }
})

const result = await Effect.runPromise(program.pipe(Effect.provide(layer), Effect.scoped))
console.log(JSON.stringify(result))
