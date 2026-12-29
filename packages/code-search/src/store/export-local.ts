import { Database } from "bun:sqlite"
import { mkdir, readFile, rename, rm, stat, writeFile, chmod } from "node:fs/promises"
import { dirname, join } from "node:path"
import type { StoredChunk } from "../types.ts"

/**
 * Moves a LanceDB index to the local store's single SQLite file, without embedding anything again.
 * The Rust local store reads the file as it is: same tables, same format marker, vectors as 32-bit floats.
 * The LanceDB folder is only read. Nothing calls this yet; the last TypeScript release will.
 */

/** The format marker of the local store. The Rust store refuses a file with another marker. */
export const LOCAL_FORMAT = "yukioshi-local-v1"

/** Same tables and columns as the Rust store, so both programs read one file. */
const SCHEMA = `
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, hash TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS chunks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    text TEXT NOT NULL,
    vector BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS chunks_by_path ON chunks (path);
`

export interface ExportLocalOptions {
  /** The LanceDB folder, the one the LanceDB store was opened with. It is only read. */
  source: string
  /** The SQLite file to write. It must not exist yet. */
  target: string
}

export interface ExportLocalSummary {
  model: string
  dimension: number
  files: number
  chunks: number
}

interface LanceManifest {
  model: string
  dimension: number
  files: Record<string, string>
}

export async function exportLanceToLocal(options: ExportLocalOptions): Promise<ExportLocalSummary> {
  if (await exists(options.target)) {
    throw new Error(`${options.target} already exists; choose another file for the local index`)
  }
  const manifest = await readManifest(options.source)
  const rows = await readLanceRows(options.source, manifest.dimension)
  await mkdir(dirname(options.target), { recursive: true, mode: 0o700 })
  const temp = join(dirname(options.target), `${process.pid}-${Date.now()}.tmp`)
  try {
    await writeSqlite(temp, manifest, rows)
    await chmod(temp, 0o600)
    await rename(temp, options.target)
  } catch (error) {
    await rm(temp, { force: true })
    throw error
  }
  return {
    model: manifest.model,
    dimension: manifest.dimension,
    files: countFiles(manifest, rows),
    chunks: rows.length,
  }
}

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path)
    return true
  } catch {
    return false
  }
}

/** The manifest is read without the store's reconcile step, which clears the index when it cannot read it. */
async function readManifest(source: string): Promise<LanceManifest> {
  let parsed: unknown
  try {
    parsed = JSON.parse(await readFile(join(source, "manifest.json"), "utf8"))
  } catch {
    throw new Error(`The LanceDB index at ${source} has no readable manifest, so nothing can be exported`)
  }
  const manifest = parsed as Partial<LanceManifest>
  if (
    typeof manifest?.model !== "string" ||
    !Number.isInteger(manifest.dimension) ||
    typeof manifest.files !== "object" ||
    manifest.files === null
  ) {
    throw new Error(`The LanceDB index at ${source} has no readable manifest, so nothing can be exported`)
  }
  return manifest as LanceManifest
}

/** Reads every row of the chunks table. A missing table means no chunks. */
async function readLanceRows(source: string, dimension: number): Promise<StoredChunk[]> {
  const lancedb = await loadLanceDb()
  const db = await lancedb.connect(source)
  try {
    const names = await db.tableNames()
    if (!names.includes("chunks")) return []
    const table = await db.openTable("chunks")
    const rows = await table.query().toArray()
    return rows.map((row) => {
      const vector = Array.from(row.vector as ArrayLike<number>)
      if (vector.length !== dimension) {
        throw new Error(`A LanceDB row holds ${vector.length} numbers, the manifest says ${dimension}`)
      }
      return {
        path: String(row.path),
        startLine: Number(row.startLine),
        endLine: Number(row.endLine),
        text: String(row.text),
        vector,
      }
    })
  } finally {
    db.close()
  }
}

async function loadLanceDb(): Promise<typeof import("@lancedb/lancedb")> {
  return import("@lancedb/lancedb")
}

async function writeSqlite(file: string, manifest: LanceManifest, rows: StoredChunk[]): Promise<void> {
  // An empty file made with owner-only rights first, so no other user can read the vectors while they are written.
  await writeFile(file, "", { mode: 0o600 })
  const db = new Database(file)
  try {
    db.exec("PRAGMA journal_mode = DELETE")
    db.exec(SCHEMA)
    db.transaction(() => {
      writeMeta(db, manifest)
      writeFiles(db, manifest, rows)
      writeChunks(db, rows)
    })()
  } finally {
    db.close()
  }
}

function writeMeta(db: Database, manifest: LanceManifest): void {
  const insert = db.prepare("INSERT INTO meta (key, value) VALUES (?1, ?2)")
  insert.run("format", LOCAL_FORMAT)
  insert.run("model", manifest.model)
  insert.run("dimension", String(manifest.dimension))
}

/** Every manifest entry, then the paths that have rows but no entry, with an empty hash, as the LanceDB store lists them. */
function writeFiles(db: Database, manifest: LanceManifest, rows: StoredChunk[]): void {
  const insert = db.prepare("INSERT INTO files (path, hash) VALUES (?1, ?2)")
  for (const [path, hash] of Object.entries(manifest.files)) insert.run(path, String(hash))
  for (const path of pathsWithoutEntry(manifest, rows)) insert.run(path, "")
}

function pathsWithoutEntry(manifest: LanceManifest, rows: StoredChunk[]): string[] {
  const missing = new Set<string>()
  for (const row of rows) {
    if (!Object.hasOwn(manifest.files, row.path)) missing.add(row.path)
  }
  return [...missing]
}

function writeChunks(db: Database, rows: StoredChunk[]): void {
  const insert = db.prepare(
    "INSERT INTO chunks (path, start_line, end_line, text, vector) VALUES (?1, ?2, ?3, ?4, ?5)",
  )
  for (const row of rows) {
    insert.run(row.path, row.startLine, row.endLine, row.text, encodeVector(row.vector))
  }
}

/** Little-endian 32-bit floats, the same bytes the Rust store writes on any system. */
export function encodeVector(vector: number[]): Uint8Array {
  const bytes = new Uint8Array(vector.length * 4)
  const view = new DataView(bytes.buffer)
  vector.forEach((value, index) => view.setFloat32(index * 4, value, true))
  return bytes
}

function countFiles(manifest: LanceManifest, rows: StoredChunk[]): number {
  return Object.keys(manifest.files).length + pathsWithoutEntry(manifest, rows).length
}
