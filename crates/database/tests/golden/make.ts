// Builds the golden cases for the Rust database crate by running the TypeScript
// migrations through bun. For every migration step k, a database is migrated to
// step k by the TypeScript code, given made-up rows and made-up blob files, and
// then opened by the TypeScript production path to get the expected final state.
// Run from the worktree root with bun:
//   bun crates/database/tests/golden/make.ts
// Everything written here is made-up data; no path, name or key of a real machine.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import os from "node:os"
import path from "node:path"
import { Database as SqliteFile } from "bun:sqlite"
import { migrations } from "../../../../packages/core/src/database/migration.gen.ts"
import * as DatabaseMigration from "../../../../packages/core/src/database/migration.ts"
import * as Database from "../../../../packages/core/src/database/database.ts"
import * as Global from "../../../../packages/util/src/global.ts"

const here = path.dirname(new URL(import.meta.url).pathname)
const coreRequire = createRequire(path.resolve(here, "../../../../packages/core/package.json"))
const { Effect, Layer } = await import(coreRequire.resolve("effect"))
const { sql } = await import(coreRequire.resolve("drizzle-orm"))
const { SqliteClient } = await import(coreRequire.resolve("@effect/sql-sqlite-bun"))
const { EffectDrizzleSqlite } = await import("../../../../packages/core/src/database/drizzle.ts")

// Blob names follow the BlobStore.ID pattern: blob_ + 12 hex + 14 alphanumerics.
const BLOB_PNG = "blob_0123456789abAbCdEfGhIjKlMn"
const BLOB_MP4 = "blob_fedcba987654ZyXwVuTsRqPo"
const BLOB_MISSING = "blob_000000000001QqWwEeRrTtYy"
const BLOB_ORPHAN = "blob_fedcba98765400000000000000"
const MTIME_SECONDS = 1767225600
const PNG = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.alloc(40, 7)])
const MP4 = Buffer.concat([Buffer.from([0, 0, 0, 0x18]), Buffer.from("ftypisom"), Buffer.alloc(24, 3)])
const PDF = Buffer.concat([Buffer.from("%PDF-1.4\n"), Buffer.alloc(20, 9)])
const DATA_FILES = [
  { path: `blobs/${BLOB_PNG}`, bytes: PNG },
  { path: `blobs/${BLOB_MP4}`, bytes: MP4 },
  { path: `blobs/${BLOB_ORPHAN}`, bytes: PDF },
  { path: "blobs/notes.txt", bytes: Buffer.from("not a blob") },
]

const JSON_COLUMN = /data|value|metadata|manifest|receipt|extra|diffs|revert|permission|values|config|payload|usage|result|args|options|summary|input|output|delivery|entry/
const ARRAY_COLUMN = /sandboxes|bindings|crons|diffs/
const PATH_COLUMN = /^(directory|worktree|path)$/

function literal(value: unknown): string {
  if (value === null || value === undefined) return "NULL"
  if (typeof value === "number") return String(value)
  if (value instanceof Uint8Array) return `X'${Buffer.from(value).toString("hex")}'`
  return `'${String(value).replaceAll("'", "''")}'`
}

// Every row is made up. Text columns get values that name their table and column, JSON-looking columns get valid
// JSON, and nullable columns stay NULL on the second row. A row a CHECK constraint refuses is skipped.
function seedValue(table: string, column: { name: string; type: string; notnull: number }, index: number) {
  if (column.name === "id" && column.type.toLowerCase() === "text") return `${table}_made_up_${index}`
  if (/int/i.test(column.type)) return 1000 + index
  if (/real|floa|doub/i.test(column.type)) return 0.5 + index
  if (PATH_COLUMN.test(column.name)) return `/made-up/${table}/${column.name}/${index}`
  if (JSON_COLUMN.test(column.name)) return ARRAY_COLUMN.test(column.name) ? "[]" : "{}"
  return `${table}.${column.name}.${index}`
}

function seedTable(db: SqliteFile, table: string) {
  const columns = db.query(`PRAGMA table_info(${JSON.stringify(table)})`).all() as {
    name: string
    type: string
    notnull: number
  }[]
  for (let index = 0; index < 2; index++) {
    const values = columns.map((column) => {
      if (index === 1 && !column.notnull && column.name !== "id") return null
      return seedValue(table, column, index)
    })
    const names = columns.map((column) => `"${column.name}"`).join(", ")
    try {
      db.run(`INSERT INTO "${table}" (${names}) VALUES (${values.map(literal).join(", ")})`)
    } catch {
      // A made-up value can break a CHECK constraint; that table keeps the rows it accepted.
    }
  }
}

function seedBlobs(db: SqliteFile) {
  const rows = [
    [BLOB_PNG, "image/png", PNG.length],
    [BLOB_MP4, "video/mp4", MP4.length],
    [BLOB_MISSING, "image/jpeg", 99],
  ] as const
  for (const [id, mime, bytes] of rows) {
    db.run(
      `INSERT INTO blob_v2 (id, session_id, mime, bytes, name, time_created, time_updated) VALUES (?, NULL, ?, ?, ?, ?, ?)`,
      [id, mime, bytes, `${id}.bin`, MTIME_SECONDS * 1000, MTIME_SECONDS * 1000],
    )
  }
}

function seedRows(db: SqliteFile, skip: string[]) {
  const tables = (
    db.query(`SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'migration'`).all() as {
      name: string
    }[]
  ).map((row) => row.name)
  for (const table of tables) {
    if (skip.includes(table)) continue
    if (table === "blob_v2") seedBlobs(db)
    else seedTable(db, table)
  }
}

// The input is the SQL that rebuilds the database: each schema object, then every row.
function dumpStatements(db: SqliteFile) {
  const statements: string[] = []
  const objects = db
    .query(`SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid`)
    .all() as { type: string; name: string; tbl_name: string; sql: string }[]
  for (const object of objects) statements.push(`${object.sql};`)
  for (const object of objects.filter((item) => item.type === "table")) {
    const rows = db.query(`SELECT * FROM "${object.name}"`).all() as Record<string, unknown>[]
    for (const row of rows) {
      const names = Object.keys(row).map((name) => `"${name}"`)
      statements.push(`INSERT INTO "${object.name}" (${names.join(", ")}) VALUES (${Object.values(row).map(literal).join(", ")});`)
    }
  }
  return statements
}

// The output is the final schema, the migration ids and every table's rows, sorted so both sides compare equal.
function dumpState(db: SqliteFile, dataDir: string) {
  const schema = db
    .query(`SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY name`)
    .all()
  const migrationIds = (db.query(`SELECT id FROM migration ORDER BY id`).all() as { id: string }[]).map((row) => row.id)
  const tables: Record<string, { columns: string[]; rows: unknown[][] }> = {}
  const names = (db.query(`SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name`).all() as { name: string }[]).map(
    (row) => row.name,
  )
  for (const name of names) {
    if (name === "migration") continue
    const columns = (db.query(`PRAGMA table_info("${name}")`).all() as { name: string }[]).map((column) => column.name)
    const rows = (db.query(`SELECT * FROM "${name}"`).all() as Record<string, unknown>[]).map((row) => columns.map((c) => row[c]))
    tables[name] = { columns, rows: rows.map((row) => row.map((v) => (v instanceof Uint8Array ? Array.from(v) : v))).sort(byText) }
  }
  const blobDir = path.join(dataDir, "blobs")
  const blobFiles = existsSync(blobDir) ? readdirSync(blobDir).sort() : []
  return { migrationIds, schema, tables, blobFiles }
}

function byText(a: unknown, b: unknown) {
  return JSON.stringify(a) < JSON.stringify(b) ? -1 : JSON.stringify(a) > JSON.stringify(b) ? 1 : 0
}

function writeDataFiles(dataDir: string) {
  mkdirSync(path.join(dataDir, "blobs"), { recursive: true })
  for (const file of DATA_FILES) {
    const target = path.join(dataDir, file.path)
    writeFileSync(target, file.bytes)
    utimesSync(target, MTIME_SECONDS, MTIME_SECONDS)
  }
}

function blobFilesOf(dataDir: string) {
  const directory = path.join(dataDir, "blobs")
  if (!existsSync(directory)) return []
  return readdirSync(directory)
    .sort()
    .map((name) => ({
      path: `blobs/${name}`,
      base64: readFileSync(path.join(directory, name)).toString("base64"),
      mtimeMs: Math.floor(statSync(path.join(directory, name)).mtimeMs),
    }))
}

const dataFiles = DATA_FILES.map((file) => ({
  path: file.path,
  base64: file.bytes.toString("base64"),
  mtimeMs: MTIME_SECONDS * 1000,
}))

const root = mkdtempSync(path.join(os.tmpdir(), "yk-db-golden-"))
const outDir = path.resolve(here)

// Builds the database as the TypeScript code did at step `index`: the migrations 0..index, applied in order.
async function buildAtStep(dir: string, index: number, dataDir: string, stateDir: string) {
  const file = path.join(dir, "yukioshi.db")
  const program = DatabaseMigration.applyOnly
    ? Effect.gen(function* () {
        const db = yield* EffectDrizzleSqlite.makeWithDefaults()
        yield* DatabaseMigration.applyOnly(db, migrations.slice(0, index + 1))
      })
    : undefined
  await Effect.runPromise(
    program.pipe(
      Effect.provide(SqliteClient.layer({ filename: file })),
      Effect.provide(Global.layerWith({ data: dataDir, state: stateDir })),
      Effect.scoped,
    ),
  )
  return file
}

async function runProduction(file: string, dataDir: string, stateDir: string) {
  await Effect.runPromise(
    Layer.build(
      Database.layer({ path: file }).pipe(Layer.provide(Global.layerWith({ data: dataDir, state: stateDir }))),
    ).pipe(Effect.scoped),
  )
}

// Fresh databases: the production path on an empty file.
async function freshGolden() {
  const dir = path.join(root, "fresh")
  const dataDir = path.join(dir, "data")
  const stateDir = path.join(dir, "state")
  mkdirSync(dataDir, { recursive: true })
  mkdirSync(stateDir, { recursive: true })
  const file = path.join(dir, "yukioshi.db")
  await runProduction(file, dataDir, stateDir)
  const db = new SqliteFile(file, { readonly: true })
  const expected = dumpState(db, dataDir)
  db.close()
  return { input: { sql: [], dataFiles: [] }, expected }
}

// Made-up rows go in first. A later TypeScript migration can refuse some made-up rows (for example, SQLite will not
// add a NOT NULL column without a default to a table that has rows). The step is then built again with fewer rows:
// every table, then all but blob_v2 and workspace, then none. The `seeded` field records which tier was kept.
const TIERS: { label: string; skip: string[] | null }[] = [
  { label: "all", skip: [] },
  { label: "partial", skip: ["blob_v2", "workspace"] },
  { label: "none", skip: null },
]

async function stepGolden(index: number) {
  for (const [tier, { label, skip }] of TIERS.entries()) {
    try {
      return { ...(await buildStep(index, skip, label)), seeded: label }
    } catch (error) {
      console.log(`step ${index}: ${label} rows refused by a later migration (${String(error).slice(0, 100).replace(/\s+/g, " ")})`)
      if (tier === TIERS.length - 1) throw error
    }
  }
  throw new Error(`step ${index} cannot be built`)
}

async function buildStep(index: number, skip: string[] | null, label: string) {
  const dir = path.join(root, `step-${index}-${label}`)
  const dataDir = path.join(dir, "data")
  const stateDir = path.join(dir, "state")
  mkdirSync(dataDir, { recursive: true })
  mkdirSync(stateDir, { recursive: true })
  writeDataFiles(dataDir)
  const file = await buildAtStep(dir, index, dataDir, stateDir)
  const statements = skip === null ? dumpStatements(new SqliteFile(file)) : seedAndDump(file, skip)
  // The building steps may already have written blob files (adopted or hashed), so the input carries the folder as it
  // stands now, not only the files written above.
  const inputFiles = blobFilesOf(dataDir)
  await runProduction(file, dataDir, stateDir)
  const done = new SqliteFile(file, { readonly: true })
  const expected = dumpState(done, dataDir)
  done.close()
  return { input: { sql: statements, dataFiles: inputFiles }, expected }
}

function seedAndDump(file: string, skip: string[]) {
  const db = new SqliteFile(file)
  seedRows(db, skip)
  const statements = dumpStatements(db)
  db.close()
  return statements
}

function write(name: string, value: unknown) {
  writeFileSync(path.join(outDir, name), JSON.stringify(value) + "\n")
}

write("fresh.json", { id: "fresh", ...(await freshGolden()) })
for (let index = 0; index < migrations.length; index++) {
  const name = `step-${String(index).padStart(2, "0")}.json`
  write(name, { id: migrations[index].id, step: index, ...(await stepGolden(index)) })
}
rmSync(root, { recursive: true, force: true })
console.log(`wrote fresh.json and ${migrations.length} step files to ${outDir}`)
