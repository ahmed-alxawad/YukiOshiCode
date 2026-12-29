// Builds the session goldens with the real TypeScript services (bus, session projector, session store) under bun.
// Run only through the wrapper, which gives an empty temporary home:
//   bun crates/database/tests/golden/session/make.ts
// Every id, time and value is made up. Two cases are written:
//   read-input.json / read-expect.json: 150 sessions, 5000 messages, forks of blobs, archived and deleted sessions;
//     the expected results are what the TypeScript store returns for a set of list, get, message and model reads.
//   write-input.json / write-actions.json / write-expect.json: a small database, the same actions run by the
//     TypeScript projector, and every session table afterwards.
import "../../../../../packages/core/test/preload.ts"
import { writeFileSync } from "node:fs"
import path from "node:path"
import { Database as SqliteFile } from "bun:sqlite"
import { createRequire } from "node:module"
// The script sits outside packages/core, so effect is loaded from there, the same copy the core code uses.
const coreRequire = createRequire(path.resolve(import.meta.dir, "../../../../../packages/core/package.json"))
const { DateTime, Effect, Schema } = await import(coreRequire.resolve("effect"))
import { AppNodeBuilder } from "../../../../../packages/core/src/effect/app-node-builder.ts"
import { LayerNode } from "../../../../../packages/util/src/effect/layer-node.ts"
import { Bus } from "../../../../../packages/core/src/bus.ts"
import { Database } from "../../../../../packages/core/src/database/database.ts"
import { ProjectTable } from "../../../../../packages/core/src/project/sql.ts"
import { SessionProjector } from "../../../../../packages/core/src/session/projector.ts"
import { SessionHistory } from "../../../../../packages/core/src/session/history.ts"
import { SessionMessageTable, SessionPartTable, SessionTable, BlobRefTable } from "../../../../../packages/core/src/session/sql.ts"
import { SessionStore } from "../../../../../packages/core/src/session/store.ts"
import { BlobV2Table } from "../../../../../packages/core/src/blob-store/sql.ts"
import { SessionEvent } from "../../../../../packages/schema/src/session-event.ts"
import { SessionMessage } from "../../../../../packages/schema/src/session-message.ts"
import { Event } from "../../../../../packages/schema/src/event.ts"
import { Project } from "../../../../../packages/schema/src/project.ts"
import { Agent } from "../../../../../packages/schema/src/agent.ts"
import { Model } from "../../../../../packages/schema/src/model.ts"
import { Provider } from "../../../../../packages/schema/src/provider.ts"
import { Session } from "../../../../../packages/schema/src/session.ts"

const here = path.dirname(new URL(import.meta.url).pathname)
const outDir = here
const work = process.env.TMPDIR ?? "/tmp"
const BASE = 1767225600000
const MODEL = { id: Model.ID.make("golden-model"), providerID: Provider.ID.make("golden-provider") }
const PROJECT = Project.ID.global

const sessionId = (index: number) => `ses_golden_${String(index).padStart(4, "0")}`
const messageId = (index: number) => `msg_golden_${String(index).padStart(6, "0")}`

const layerFor = (file: string) =>
  AppNodeBuilder.build(LayerNode.group([Database.node, Bus.node, SessionProjector.node, SessionStore.node]), [
    Bus.node.replace(Bus.configured({ persist: true })),
    Database.node.replace(Database.configured({ path: file })),
  ])

const seqBySession = new Map<string, number>()

// Replays a durable event at a fixed time with the next sequence number of its session, as a replica would.
const replay = (bus: Bus.Interface, definition: { type: string; durable: { version: number } }, sessionID: string, created: number, data: Record<string, unknown>) => {
  // A session's first durable event has sequence 0, as the bus expects.
  const seq = seqBySession.get(sessionID) ?? 0
  seqBySession.set(sessionID, seq + 1)
  return bus.replay({
    id: Event.ID.create(),
    created,
    aggregateID: sessionID,
    seq,
    type: `${definition.type}.${definition.durable.version}`,
    data: { sessionID, ...data },
  } as never)
}

const TITLES = ["Plan for 25% done", "Fix_bug", "Ünïcode ÉTÉ", "İstanbul notes", "[draft] * review", "Quarterly review", "ταξίδι log"]
const DIRECTORIES = ["/golden/project", "/golden/project/packages/app", "/golden/other"]

// The message templates: every part type (text, reasoning, tool in four states) and every message kind the projector
// stores without media. The TypeScript encoders turn each one into the stored row.
function messageFor(index: number, created: number): SessionMessage.Info {
  const base = { id: SessionMessage.ID.make(messageId(index)), time: { created: DateTime.makeUnsafe(created) } }
  const time = (offset: number) => DateTime.makeUnsafe(created + offset)
  const text = { type: "text" as const, text: `golden text ${index}` }
  const reasoning = { type: "reasoning" as const, text: `golden reasoning ${index}`, time: { created: time(1) } }
  const tool = (state: Record<string, unknown>) =>
    ({ type: "tool" as const, id: `call_golden_${index}`, name: "shell", executed: true, state, time: { created: time(2), completed: time(3) } }) as never
  const completed = {
    status: "completed" as const,
    input: { command: "echo golden" },
    content: [{ type: "text" as const, text: "golden output" }],
  }
  const assistant = (content: unknown[], done: boolean) =>
    ({
      ...base,
      type: "assistant" as const,
      agent: Agent.ID.make("build"),
      model: MODEL,
      content,
      time: done ? { created: time(0), completed: time(4) } : { created: time(0) },
    }) as never
  switch (index % 12) {
    case 0: return { ...base, type: "user", text: `golden prompt ${index}`, files: [], agents: [], skills: [] } as never
    case 1: return { ...base, type: "synthetic", text: `golden synthetic ${index}` } as never
    case 2: return { ...base, type: "system", text: `golden system ${index}` } as never
    case 3: return { ...base, type: "idle", outcome: "succeeded" } as never
    case 4: return { ...base, type: "agent-switched", agent: Agent.ID.make("plan") } as never
    case 5: return { ...base, type: "model-switched", model: MODEL } as never
    case 6: return assistant([text, reasoning, tool(completed)], true)
    case 7: return assistant([text], false)
    case 8: return assistant([tool({ status: "running", input: {}, metadata: {} })], false)
    case 9: return assistant([tool({ status: "streaming", input: "{}" })], false)
    case 10: return assistant([reasoning], true)
    default: return assistant([text, tool(completed)], true)
  }
}

// The stored form, as the projector's insertMessage writes it: the envelope, and assistant content as part rows.
function storedRow(message: SessionMessage.Info) {
  const { id: _id, type, ...data } = Schema.encodeSync(SessionMessage.Info)(message) as Record<string, unknown>
  const parts = message.type === "assistant" ? message.content : []
  const envelope = "content" in data && parts.length > 0 ? { ...data, content: [] } : data
  return {
    id: message.id,
    type,
    timeCreated: DateTime.toEpochMillis(message.time.created),
    envelope,
    parts: parts.map((part, ordinal) => ({ ordinal, part: SessionHistory.encodePart(part as never) })),
  }
}

const sessionsFixture = (count: number) =>
  Effect.gen(function* () {
    const database = yield* Database.Service
    const bus = yield* Bus.Service
    yield* database.db.insert(ProjectTable).values({ id: PROJECT, worktree: "/golden/project", sandboxes: [] }).run()
    for (let index = 1; index <= count; index++) {
      const id = sessionId(index)
      const created = BASE + index * 1000
      const directory = DIRECTORIES[index % 3]!
      const data: Record<string, unknown> = {
        projectID: PROJECT,
        location: index % 4 === 0 ? { directory, workspaceID: "wrk_golden_a" } : { directory },
        slug: `golden-${index}`,
        version: "golden",
      }
      if (index % 3 === 1) data.subpath = "packages/app"
      if (index % 3 === 2) data.subpath = ""
      if (index % 5 === 0 && index > 5) data.parentID = sessionId(index - 5)
      if (index % 6 !== 0) data.title = `${TITLES[index % TITLES.length]} ${index}`
      if (index % 2 === 0) data.model = MODEL
      yield* replay(bus, SessionEvent.Created, id, created, data)
    }
  })

// Inserts the messages a session holds. Sessions get messages in turn, so every session has a run of them.
const messagesFixture = (count: number, sessions: number, tail: string) =>
  Effect.gen(function* () {
    const database = yield* Database.Service
    const firstMessageOf = new Map<string, string>()
    const survivors = Array.from({ length: sessions }, (_, offset) => sessionId(offset + 1)).filter((_, offset) => (offset + 1) % 11 !== 0)
    const messageSeq = new Map<string, number>()
    for (let index = 0; index < count; index++) {
      // The bulk of the messages go to sessions that survive the deletes, so they all stay in the database.
      // The last few go to a deleted session, to show that its messages leave with it.
      const session = index < count - 12 ? survivors[(index * 7) % survivors.length]! : tail
      const message = messageFor(index, BASE + 500_000 + index * 100)
      const row = storedRow(message)
      // A message's seq is its place in the session, counted apart from the bus sequence of events.
      const seq = (messageSeq.get(session) ?? 0) + 1
      messageSeq.set(session, seq)
      yield* database.db
        .insert(SessionMessageTable)
        .values({
          id: row.id,
          session_id: session,
          type: row.type as never,
          seq,
          time_created: row.timeCreated,
          time_updated: row.timeCreated,
          data: row.envelope as never,
        })
        .run()
      for (const part of row.parts) {
        yield* database.db
          .insert(SessionPartTable)
          .values({
            message_id: row.id,
            session_id: session,
            ordinal: part.ordinal,
            type: part.part.type as never,
            call_id: part.part.type === "tool" ? part.part.id : null,
            time_created: row.timeCreated,
            time_updated: row.timeCreated,
            data: part.part as never,
          })
          .run()
      }
      if (!firstMessageOf.has(session)) firstMessageOf.set(session, row.id)
    }
    return firstMessageOf
  })

const hex64 = (value: number) => value.toString(16).padStart(64, "0")
const blobId = (index: number) => `blob_${index.toString(16).padStart(12, "0")}GoldenBlob${String(index).padStart(4, "0")}`

// Blob rows: sessions 13, 26, ... hold one blob each; neighbours share its bytes, so a delete keeps it while another
// session still refers to it.
const blobFixture = (firstMessageOf: Map<string, string>, sessions: number) =>
  Effect.gen(function* () {
    const database = yield* Database.Service
    for (let index = 13; index <= sessions; index += 13) {
      const session = sessionId(index)
      const message = firstMessageOf.get(session)
      if (!message) continue
      const hash = hex64(Math.floor(index / 26) + 1)
      yield* database.db
        .insert(BlobV2Table)
        .values({ id: blobId(index), session_id: null, hash, mime: "image/png", bytes: 40, name: "golden.png", time_created: BASE, time_updated: BASE } as never)
        .run()
      yield* database.db
        .insert(BlobRefTable)
        .values({ session_id: session, message_id: message, blob_id: blobId(index), seq: 1 } as never)
        .run()
    }
  })

// Writes every table's rows as the SQL that rebuilds them, so the Rust side can open the same file.
function dumpStatements(db: SqliteFile): string[] {
  const statements: string[] = []
  const objects = db
    .query(`SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid`)
    .all() as { type: string; name: string; sql: string }[]
  for (const object of objects) statements.push(`${object.sql};`)
  for (const object of objects.filter((item) => item.type === "table")) {
    for (const row of db.query(`SELECT * FROM "${object.name}"`).all() as Record<string, unknown>[]) {
      const names = Object.keys(row).map((name) => `"${name}"`).join(", ")
      const values = Object.values(row).map(sqlLiteral).join(", ")
      statements.push(`INSERT INTO "${object.name}" (${names}) VALUES (${values});`)
    }
  }
  return statements
}

function sqlLiteral(value: unknown): string {
  if (value === null || value === undefined) return "NULL"
  if (typeof value === "number") return String(value)
  if (value instanceof Uint8Array) return `X'${Buffer.from(value).toString("hex")}'`
  return `'${String(value).replaceAll("'", "''")}'`
}

// Parses JSON-looking text, so both sides compare documents and not spelling.
function cell(value: unknown): unknown {
  if (typeof value === "string" && (value.startsWith("{") || value.startsWith("["))) {
    try {
      return JSON.parse(value)
    } catch {
      return value
    }
  }
  return value
}

const PRIMARY_KEYS: Record<string, string> = {
  project: "id",
  session_v2: "id",
  session_message: "id",
  session_part: "message_id, ordinal",
  blob_v2: "id",
  blob_ref_v2: "session_id, message_id, blob_id",
  blob: "hash",
  blob_ref: "session_id, message_id, hash",
}

// The rows of the session tables, in primary key order, as JSON values.
function dumpTables(db: SqliteFile) {
  const tables: Record<string, Record<string, unknown>[]> = {}
  for (const [table, key] of Object.entries(PRIMARY_KEYS)) {
    tables[table] = (db.query(`SELECT * FROM "${table}" ORDER BY ${key}`).all() as Record<string, unknown>[]).map((row) =>
      Object.fromEntries(Object.entries(row).map(([name, value]) => [name, cell(value)])),
    )
  }
  return tables
}

export const LISTS = [
  { name: "all", input: {} },
  { name: "all-asc-limit-7", input: { order: "asc", limit: 7 } },
  { name: "directory-root", input: { directory: DIRECTORIES[0] } },
  { name: "directory-other-active", input: { directory: DIRECTORIES[2], archived: false } },
  { name: "project-root", input: { project: PROJECT, subpath: "" } },
  { name: "project-subpath", input: { project: PROJECT, subpath: "packages/app" } },
  { name: "project-all-paths", input: { project: PROJECT } },
  { name: "archived", input: { archived: true } },
  { name: "roots", input: { parentID: null } },
  { name: "children-of-5", input: { parentID: sessionId(5) } },
  { name: "search-plan", input: { search: "plan" } },
  { name: "search-percent", input: { search: "%" } },
  { name: "search-underscore", input: { search: "_" } },
  { name: "search-unicode-upper", input: { search: "ÉTÉ" } },
  { name: "search-brackets", input: { search: "[draft] *" } },
  { name: "workspace", input: { workspaceID: "wrk_golden_a" } },
]

// Paging: an anchor taken from the fixture, read in both directions.
function anchorInputs(time: number, id: string) {
  return [
    { name: "anchor-next-asc", input: { anchor: { id, time, direction: "next" }, order: "asc", limit: 5 } },
    { name: "anchor-previous-desc", input: { anchor: { id, time, direction: "previous" }, order: "desc", limit: 4 } },
    { name: "anchor-next-desc", input: { anchor: { id, time, direction: "next" }, limit: 3 } },
  ]
}

const readProgram = (sessions: number, messages: number) =>
  Effect.gen(function* () {
    const bus = yield* Bus.Service
    const store = yield* SessionStore.Service
    yield* sessionsFixture(sessions)
    const firstMessageOf = yield* messagesFixture(messages, sessions, sessionId(11))
    yield* blobFixture(firstMessageOf, sessions)
    // Archive, unarchive, rename, usage, and delete happen after the rows exist, as they do in a running server.
    for (let index = 1; index <= sessions; index++) {
      const id = sessionId(index)
      const created = BASE + index * 1000
      if (index % 7 === 0) yield* replay(bus, SessionEvent.Archived, id, created + 900, {})
      if (index % 14 === 0) yield* replay(bus, SessionEvent.Unarchived, id, created + 950, {})
      if (index % 4 === 2) yield* replay(bus, SessionEvent.Renamed, id, created + 500, { title: `${TITLES[index % TITLES.length]} renamed ${index}` })
      if (index % 3 === 0) yield* replay(bus, SessionEvent.UsageRecorded, id, created + 600, { source: "generate", cost: index / 4, tokens: { input: 10 * index, output: index, reasoning: 0, cache: { read: index, write: 0 } } })
    }
    for (let index = 11; index <= sessions; index += 11) yield* replay(bus, SessionEvent.Deleted, sessionId(index), BASE + index * 1000 + 700, {})
    const rowAt = (id: string) => store.get(Session.ID.make(id))
    const lists: unknown[] = []
    for (const spec of LISTS) {
      const ids = yield* store.list(spec.input as never)
      lists.push({ ...spec, ids: ids.map((session) => session.id) })
    }
    const anchorBase = yield* rowAt(sessionId(2))
    if (anchorBase) {
      for (const spec of anchorInputs(DateTime.toEpochMillis(anchorBase.time.updated), anchorBase.id)) {
        const ids = yield* store.list(spec.input as never)
        lists.push({ ...spec, ids: ids.map((session) => session.id) })
      }
    }
    const gets: unknown[] = []
    for (const id of [sessionId(1), sessionId(11), sessionId(22), sessionId(150), "ses_golden_9999"]) {
      const info = yield* rowAt(id)
      gets.push({
        id,
        found: info !== undefined,
        title: info?.title ?? null,
        parentID: info?.parentID ?? null,
        subpath: info?.subpath ?? null,
        directory: info?.location.directory ?? null,
        archived: info ? info.time.archived !== undefined : null,
        updated: info ? DateTime.toEpochMillis(info.time.updated) : null,
        cost: info?.cost ?? null,
      })
    }
    const messageSpecs: { sessionID: string; limit?: number; order?: "asc" | "desc"; type?: string; cursor?: { id: string; direction: "next" | "previous" } }[] = []
    for (const id of [sessionId(1), sessionId(2), sessionId(150)]) {
      messageSpecs.push({ sessionID: id, limit: 3 }, { sessionID: id, order: "asc", limit: 5 }, { sessionID: id, type: "assistant", limit: 4 }, { sessionID: id })
      const all = yield* store.messages({ sessionID: Session.ID.make(id) } as never)
      const middle = all[Math.floor(all.length / 2)]
      if (middle) {
        messageSpecs.push({ sessionID: id, order: "asc", limit: 3, cursor: { id: middle.id, direction: "next" } })
        messageSpecs.push({ sessionID: id, order: "asc", limit: 2, cursor: { id: middle.id, direction: "previous" } })
      }
      messageSpecs.push({ sessionID: id, cursor: { id: "msg_missing", direction: "next" } })
    }
    const messageOut: unknown[] = []
    for (const spec of messageSpecs) {
      const rows = yield* store.messages(spec as never)
      messageOut.push({ spec, rows: rows.map((message) => ({ id: message.id, type: message.type, created: DateTime.toEpochMillis(message.time.created) })) })
    }
    const models: unknown[] = []
    for (let index = 1; index <= sessions; index++) {
      const model = yield* store.lastModel(Session.ID.make(sessionId(index)))
      models.push({ sessionID: sessionId(index), model: model ?? null })
    }
    const messageReads: unknown[] = []
    for (const id of [messageId(0), messageId(6), messageId(8), "msg_golden_missing"]) {
      const found = yield* store.message(SessionMessage.ID.make(id))
      messageReads.push({ id, sessionID: found?.sessionID ?? null, type: found?.message.type ?? null })
    }
    return { project: PROJECT, lists, gets, messages: messageOut, models, messageReads }
  })

// The write cases: the input is snapshotted, then the actions run through the TypeScript bus and projector, and the
// session tables are dumped. Rust starts from the snapshot, runs the same actions and must dump the same tables.
const writeProgram = (sessions: number, file: string) =>
  Effect.gen(function* () {
    const database = yield* Database.Service
    const bus = yield* Bus.Service
    yield* sessionsFixture(sessions)
    yield* messagesFixture(30, sessions, sessionId(6))
    // Two blobs: one only session 4 refers to, one that sessions 4 and 5 both refer to.
    const refs: [string, string, string, string][] = [
      [blobId(901), hex64(901), sessionId(4), "only"],
      [blobId(902), hex64(902), sessionId(4), "shared"],
      [blobId(903), hex64(902), sessionId(5), "shared"],
    ]
    for (const [id, hash] of [[blobId(901), hex64(901)], [blobId(902), hex64(902)]]) {
      yield* database.db.insert(BlobV2Table).values({ id, session_id: null, hash, mime: "image/png", bytes: 40, name: "golden.png", time_created: BASE, time_updated: BASE } as never).run()
    }
    yield* database.db.insert(BlobRefTable).values({ session_id: sessionId(4), message_id: messageId(0), blob_id: blobId(901), seq: 1 } as never).run()
    yield* database.db.insert(BlobRefTable).values({ session_id: sessionId(4), message_id: messageId(0), blob_id: blobId(902), seq: 1 } as never).run()
    yield* database.db.insert(BlobRefTable).values({ session_id: sessionId(5), message_id: messageId(1), blob_id: blobId(902), seq: 1 } as never).run()
    void refs
    const inputSnapshot = new SqliteFile(file, { readonly: true })
    const statements = dumpStatements(inputSnapshot)
    inputSnapshot.close()
    const T = BASE + 800_000
    const actions: Record<string, unknown>[] = []
    const create = { op: "create", id: "ses_golden_0100", projectID: PROJECT, directory: DIRECTORIES[0], slug: "golden-new", title: "New golden", time: T }
    actions.push(create)
    yield* replay(bus, SessionEvent.Created, create.id, T, { projectID: PROJECT, location: { directory: DIRECTORIES[0] }, slug: "golden-new", title: "New golden", version: "golden" })
    const rename = { op: "rename", id: sessionId(1), title: "Renamed by golden", time: T + 1 }
    actions.push(rename)
    yield* replay(bus, SessionEvent.Renamed, rename.id, rename.time, { title: rename.title })
    const archive = { op: "archive", id: sessionId(2), time: T + 2 }
    actions.push(archive)
    yield* replay(bus, SessionEvent.Archived, archive.id, archive.time, {})
    const unarchive = { op: "unarchive", id: sessionId(2), time: T + 3 }
    actions.push(unarchive)
    yield* replay(bus, SessionEvent.Unarchived, unarchive.id, unarchive.time, {})
    const usage = { op: "usage", id: sessionId(3), cost: 1.5, input: 100, output: 20, reasoning: 3, cacheRead: 7, cacheWrite: 2 }
    actions.push(usage)
    yield* replay(bus, SessionEvent.UsageRecorded, usage.id, T + 4, { source: "generate", cost: usage.cost, tokens: { input: usage.input, output: usage.output, reasoning: usage.reasoning, cache: { read: usage.cacheRead, write: usage.cacheWrite } } })
    const message = messageFor(42, T + 5)
    const row = storedRow(message)
    const insert = {
      op: "insert_message",
      sessionID: create.id,
      message: { id: row.id, type: row.type, seq: 1, timeCreated: row.timeCreated, timeUpdated: row.timeCreated, data: row.envelope, parts: row.parts.map((part) => ({ ordinal: part.ordinal, type: part.part.type, callID: part.part.type === "tool" ? part.part.id : null, timeCreated: row.timeCreated, timeUpdated: row.timeCreated, data: part.part })) },
    }
    actions.push(insert)
    yield* database.db.insert(SessionMessageTable).values({ id: row.id, session_id: create.id, type: row.type as never, seq: 1, time_created: row.timeCreated, time_updated: row.timeCreated, data: row.envelope as never }).run()
    for (const part of row.parts) yield* database.db.insert(SessionPartTable).values({ message_id: row.id, session_id: create.id, ordinal: part.ordinal, type: part.part.type as never, call_id: part.part.type === "tool" ? part.part.id : null, time_created: row.timeCreated, time_updated: row.timeCreated, data: part.part as never }).run()
    const remove = { op: "delete", id: sessionId(4) }
    actions.push(remove)
    yield* replay(bus, SessionEvent.Deleted, remove.id, T + 6, {})
    return { statements, actions }
  })

function run<A>(file: string, program: Effect.Effect<A, unknown, any>) {
  seqBySession.clear()
  return Effect.runPromise(program.pipe(Effect.provide(layerFor(file)), Effect.scoped)) as Promise<A>
}

const readFile = path.join(work, "read-golden.sqlite")
const readExpect = await run(readFile, readProgram(150, 5000))
const readDb = new SqliteFile(readFile, { readonly: true })
const readStatements = dumpStatements(readDb)
readDb.close()
writeFileSync(path.join(outDir, "read-input.json"), JSON.stringify({ statements: readStatements }, null, 1) + "\n")
writeFileSync(path.join(outDir, "read-expect.json"), JSON.stringify(readExpect, null, 1) + "\n")
console.log(`read golden: ${readStatements.length} statements, ${readExpect.lists.length} lists, ${readExpect.messages.length} message reads`)

const writeFile = path.join(work, "write-golden.sqlite")
const writeCase = await run(writeFile, writeProgram(6, writeFile))
const writeDb = new SqliteFile(writeFile, { readonly: true })
const writeTables = dumpTables(writeDb)
writeDb.close()
writeFileSync(path.join(outDir, "write-input.json"), JSON.stringify({ statements: writeCase.statements }, null, 1) + "\n")
writeFileSync(path.join(outDir, "write-actions.json"), JSON.stringify({ actions: writeCase.actions }, null, 1) + "\n")
writeFileSync(path.join(outDir, "write-expect.json"), JSON.stringify({ tables: writeTables }, null, 1) + "\n")
console.log(`write golden: ${writeCase.statements.length} statements, ${writeCase.actions.length} actions`)
