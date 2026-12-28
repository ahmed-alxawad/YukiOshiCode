// Writes the Rust crate's migration inputs from the TypeScript migrations:
// migrations/<id>.sql for each plain SQL step, migrations/schema.sql for the
// fresh-database schema, and src/migrate/catalog.rs listing every step in order.
// Run from the worktree root: bun crates/database/scripts/extract.ts
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import path from "node:path"
import { migrations } from "../../../packages/core/src/database/migration.gen.ts"
import schema from "../../../packages/core/src/database/schema.gen.ts"

const crate = path.resolve(import.meta.dir, "..")
// Effect is installed beside the core package, so resolve it from there.
const coreRequire = createRequire(path.resolve(crate, "../../packages/core/package.json"))
const { Effect } = await import(coreRequire.resolve("effect"))
type Effect = any
const sqlDir = path.join(crate, "migrations")

// Steps with logic. Each one is written by hand in Rust under src/migrate/steps.
const handWritten: Record<string, string> = {
  "20260410174513_workspace-name": "workspace_name",
  "20260511173437_session-metadata": "session_metadata",
  "20260804233008_loose_psylocke": "loose_psylocke",
  "20260805200742_import_legacy_credentials": "legacy_credentials",
  "20261130201611_blob_catalog": "blob_catalog",
  "20261202041631_blob_hash": "blob_hash",
  "20261202051500_blob_hash_cleanup": "blob_hash_cleanup",
  "20261211112203_session_asset": "session_asset",
}

// Hand-written steps whose plain DDL still comes from the TypeScript source. The draft check reads the
// migration table, so this recording tx answers every read with "no rows".
const partlySql = new Set(["20261211112203_session_asset"])

function recordStatements(run: (tx: any) => Effect) {
  const statements: string[] = []
  const tx = {
    run: (sql: string) =>
      Effect.sync(() => {
        statements.push(sql)
      }),
    get: () => Effect.succeed(undefined),
    all: () => Effect.succeed([]),
  }
  Effect.runSync(run(tx))
  return statements
}

// The TypeScript client prepares each statement string and runs only its first statement, so the rest of a string
// is dropped here as it is there. Each statement ends with a semicolon so the file runs as one batch.
function firstStatement(statement: string) {
  let quote = ""
  for (let index = 0; index < statement.length; index++) {
    const char = statement[index]
    if (quote) {
      if (char === quote) quote = ""
    } else if (char === "'" || char === '"' || char === "`") {
      quote = char
    } else if (char === ";") {
      const rest = statement.slice(index + 1).trim()
      if (rest) console.warn(`only the first statement runs in TypeScript; dropped: ${rest.slice(0, 80)}`)
      return statement.slice(0, index + 1)
    }
  }
  return statement
}

function sqlFile(statements: string[]) {
  return statements.map((statement) => {
    const trimmed = firstStatement(statement).trim()
    return trimmed.endsWith(";") ? trimmed + "\n" : trimmed + ";\n"
  })
}

rmSync(sqlDir, { recursive: true, force: true })
mkdirSync(sqlDir, { recursive: true })

const schemaSql = recordStatements((tx) => schema.up(tx))
writeFileSync(path.join(sqlDir, "schema.sql"), sqlFile(schemaSql).join("\n"))

// The loose_psylocke step has two branches and one conditional pair of statements. Each part is written to its own
// file so the Rust step can run the same statements in the same order.
const looseMarker = "20260730195856_optional_session_title"
const looseId = "20260804233008_loose_psylocke"
function recordLoose(marker: boolean, withRows: boolean) {
  const statements: string[] = []
  const tx = {
    run: (sql: string) =>
      Effect.sync(() => {
        statements.push(sql)
      }),
    get: (query: unknown) => {
      const text = JSON.stringify(query) ?? ""
      if (text.includes("migration WHERE id")) return Effect.succeed(marker ? { id: looseMarker } : undefined)
      if (text.includes("NOT EXISTS")) return Effect.succeed(undefined)
      if (text.includes("session_message LIMIT 1")) return Effect.succeed(withRows ? { one: 1 } : undefined)
      return Effect.succeed(undefined)
    },
    all: () => Effect.succeed([]),
  }
  const step = migrations.find((item: { id: string }) => item.id === looseId) as any
  Effect.runSync(step.up(tx))
  return statements
}
function writeLoose() {
  const rename = recordLoose(true, false)
  writeFileSync(path.join(sqlDir, `${looseId}.rename.sql`), sqlFile(rename).join("\n"))
  const current = recordLoose(false, true)
  const split = current.findIndex((sql) => sql.includes("CREATE TABLE migration_v1_api_message"))
  if (split < 0 || !current[split + 1]?.includes("CREATE INDEX migration_v1_api_message_idx"))
    throw new Error("loose_psylocke: conditional statements moved")
  writeFileSync(path.join(sqlDir, `${looseId}.create.sql`), sqlFile(current.slice(0, split)).join("\n"))
  writeFileSync(path.join(sqlDir, `${looseId}.v1_api.sql`), sqlFile(current.slice(split, split + 2)).join("\n"))
  writeFileSync(path.join(sqlDir, `${looseId}.rest.sql`), sqlFile(current.slice(split + 2)).join("\n"))
}
writeLoose()

const entries: string[] = []
for (const migration of migrations) {
  const rustName = handWritten[migration.id]
  if (rustName && partlySql.has(migration.id)) {
    const file = `${migration.id}.sql`
    const statements = recordStatements((tx) => migration.up(tx))
    writeFileSync(
      path.join(sqlDir, file),
      `-- Generated from packages/core/src/database/migration/ for ${migration.id}. Do not edit.\n` +
        sqlFile(statements).join("\n"),
    )
  }
  if (rustName) {
    entries.push(
      `    Step { id: "${migration.id}", foreign_keys: ${migration.foreignKeys !== false}, body: Body::Rust(steps::${rustName}::run) },`,
    )
    continue
  }
  if (!("statements" in migration)) throw new Error(`No Rust port for imperative step ${migration.id}`)
  // Plain steps are records of statements; reaching here means the step is not hand-written.
  const file = `${migration.id}.sql`
  writeFileSync(
    path.join(sqlDir, file),
    `-- Generated from packages/core/src/database/migration/ for ${migration.id}. Do not edit.\n` +
      sqlFile(migration.statements as string[]).join("\n"),
  )
  entries.push(
    `    Step { id: "${migration.id}", foreign_keys: ${migration.foreignKeys !== false}, body: Body::Sql(include_str!("../../migrations/${file}")) },`,
  )
}

const unknown = Object.keys(handWritten).filter((id) => !migrations.some((m) => m.id === id))
if (unknown.length) throw new Error(`Hand-written steps not in the TypeScript list: ${unknown.join(", ")}`)

writeFileSync(
  path.join(crate, "src/migrate/catalog.rs"),
  [
    "// Generated by crates/database/scripts/extract.ts from the TypeScript migration list. Do not edit.",
    "",
    "use super::{Body, Step, steps};",
    "",
    `pub(super) const STEPS: &[Step] = &[`,
    ...entries,
    "];",
    "",
  ].join("\n"),
)
console.log(`wrote ${migrations.length} steps, ${readdirSync(sqlDir).length} sql files`)
