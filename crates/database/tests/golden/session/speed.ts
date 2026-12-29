// The TypeScript half of the speed comparison, on one database file. Run only through the wrapper:
//   bun crates/database/tests/golden/session/speed.ts make <file>
//   bun crates/database/tests/golden/session/speed.ts measure <file>
// `make` writes 2,000 made-up sessions and one session with 5,000 user messages. `measure` opens the file with the
// TypeScript database layer, then times the session list, and the load of the 5,000-message session, and prints
// the times and the peak resident memory as one JSON line.
import "../../../../../packages/core/test/preload.ts"
import { createRequire } from "node:module"
import path from "node:path"
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { Bus } from "../../../../../packages/core/src/bus.ts"
import { Database } from "../../../../../packages/core/src/database/database.ts"
import { SessionProjector } from "../../../../../packages/core/src/session/projector.ts"
import { SessionStore } from "../../../../../packages/core/src/session/store.ts"
import { SessionMessage } from "../../../../../packages/schema/src/session-message.ts"
import { Session } from "../../../../../packages/schema/src/session.ts"

// effect is loaded from packages/core, the same copy the core code uses.
const coreRequire = createRequire(path.resolve(import.meta.dir, "../../../../../packages/core/package.json"))
const { DateTime, Effect, Schema } = await import(coreRequire.resolve("effect"))

const [mode, file] = process.argv.slice(2)
const SESSIONS = 2000
const MESSAGES = 5000
const BIG = "ses_speed_big"
const BASE = 1767225600000

if (mode === "make") {
  const boot = AppNodeBuilder.build(LayerNode.group([Database.node, Bus.node, SessionProjector.node, SessionStore.node]), [
    Database.node.replace(Database.configured({ path: file! })),
  ])
  const makeProgram = Effect.gen(function* () {
    const database = yield* Database.Service
    yield* database.db.run(`INSERT INTO project (id, worktree, sandboxes, time_created, time_updated) VALUES ('global', '/speed/project', '[]', 1, 1)`)
    const rows = []
    for (let index = 0; index < SESSIONS; index++) {
      rows.push(`('ses_speed_${String(index).padStart(5, "0")}', 'global', NULL, NULL, 'speed-${index}', '/speed/project', NULL, 'Speed session ${index}', 'speed', ${BASE + index}, ${BASE + index})`)
    }
    rows.push(`('${BIG}', 'global', NULL, NULL, 'speed-big', '/speed/project', NULL, 'Big session', 'speed', ${BASE}, ${BASE})`)
    for (let start = 0; start < rows.length; start += 500) {
      yield* database.db.run(
        `INSERT INTO session_v2 (id, project_id, workspace_id, parent_id, slug, directory, path, title, version, time_created, time_updated) VALUES ${rows.slice(start, start + 500).join(", ")}`,
      )
    }
    for (let index = 0; index < MESSAGES; index++) {
      const message = { id: SessionMessage.ID.make(`msg_speed_${String(index).padStart(6, "0")}`), time: { created: DateTime.makeUnsafe(BASE + index) }, type: "user", text: `speed prompt ${index}`, files: [], agents: [], skills: [] }
      const data = Schema.encodeSync(SessionMessage.Info)(message as never) as Record<string, unknown>
      const { id: _id, type, ...envelope } = data
      yield* database.db.run(
        `INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) VALUES ('${message.id}', '${BIG}', '${type}', ${index + 1}, ${BASE + index}, ${BASE + index}, '${JSON.stringify(envelope).replaceAll("'", "''")}')`,
      )
    }
  })
  await Effect.runPromise(makeProgram.pipe(Effect.provide(boot), Effect.scoped))
  console.log(JSON.stringify({ made: { sessions: SESSIONS + 1, messages: MESSAGES } }))
} else if (mode === "measure") {
  const layer = AppNodeBuilder.build(LayerNode.group([Database.node, Bus.node, SessionProjector.node, SessionStore.node]), [
    Database.node.replace(Database.configured({ path: file! })),
  ])
  // Opening is the layer build: the database file is opened and checked before the first read.
  const openStart = performance.now()
  await Effect.runPromise(Effect.void.pipe(Effect.provide(layer), Effect.scoped))
  const opened = performance.now() - openStart
  const measure = Effect.gen(function* () {
    const store = yield* SessionStore.Service
    const listStart = performance.now()
    const sessions = yield* store.list({ directory: "/speed/project" } as never)
    const listed = performance.now() - listStart
    const loadStart = performance.now()
    const messages = yield* store.messages({ sessionID: Session.ID.make(BIG), order: "asc" } as never)
    const loaded = performance.now() - loadStart
    return { sessions: sessions.length, messages: messages.length, openedMs: opened, listMs: listed, loadMs: loaded }
  })
  const result = await Effect.runPromise(measure.pipe(Effect.provide(layer), Effect.scoped))
  const usage = process.resourceUsage()
  console.log(JSON.stringify({ ...result, peakRssKb: usage.maxRSS }))
}
