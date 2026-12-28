import { mkdir, readFile, writeFile } from "node:fs/promises"
import { join } from "node:path"
import { type ReplaceOps, replaceFile } from "@yukioshi/util/atomic-replace"
import type { SearchHit, StoredChunk, VectorStore } from "../types.ts"

type LanceModule = typeof import("@lancedb/lancedb")
type LanceConnection = Awaited<ReturnType<LanceModule["connect"]>>
type LanceTable = Awaited<ReturnType<LanceConnection["openTable"]>>

const TABLE_NAME = "chunks"
const MANIFEST_NAME = "manifest.json"

interface Manifest {
  model: string
  dimension: number
  files: Record<string, string>
}

interface LanceOptions {
  directory: string
  dimension: number
  model: string
}

export async function openLanceStore(options: LanceOptions): Promise<VectorStore> {
  const lancedb = await loadLanceDb()
  await mkdir(options.directory, { recursive: true })
  const db = await lancedb.connect(options.directory)
  const store = new LanceStore(db, options)
  await store.reconcileManifest()
  return store
}

async function loadLanceDb(): Promise<LanceModule> {
  try {
    return await import("@lancedb/lancedb")
  } catch (cause) {
    throw new Error(
      "LanceDB is not available on this platform (its native build is missing). " +
        "Set indexing.vectorStore to \"qdrant\" to use a Qdrant server instead.",
      { cause },
    )
  }
}

/** Single quotes are doubled so a path cannot end the SQL string early. */
export function escapeSqlString(value: string): string {
  return value.replaceAll("'", "''")
}

class LanceStore implements VectorStore {
  private readonly manifestPath: string
  private manifest: Manifest
  // Files are indexed in parallel, but the table and the manifest take one writer at a time.
  private writes: Promise<void> = Promise.resolve()

  constructor(
    private readonly db: LanceConnection,
    private readonly options: LanceOptions,
  ) {
    this.manifestPath = join(options.directory, MANIFEST_NAME)
    this.manifest = emptyManifest(options)
  }

  /** Loads the saved manifest; a different model or dimension invalidates every stored vector. */
  async reconcileManifest(): Promise<void> {
    const saved = await readManifest(this.manifestPath)
    const compatible =
      saved !== undefined &&
      saved.model === this.options.model &&
      saved.dimension === this.options.dimension
    if (compatible) {
      this.manifest = saved
      return
    }
    await this.clear()
  }

  /**
   * Also lists files that have rows but no manifest entry, with an empty hash: another process writing the same store
   * overwrites the manifest, and a file it forgot would never be removed once it is deleted or excluded.
   */
  async fileHashes(): Promise<Map<string, string>> {
    const hashes = new Map(Object.entries(this.manifest.files))
    const table = await this.openChunks()
    if (!table) return hashes
    for (const row of await table.query().select(["path"]).toArray()) {
      const path = String(row.path)
      if (!hashes.has(path)) hashes.set(path, "")
    }
    return hashes
  }

  replaceFile(path: string, hash: string, chunks: StoredChunk[]): Promise<void> {
    return this.write(() => this.writeFileRows(path, hash, chunks))
  }

  removeFile(path: string): Promise<void> {
    return this.write(() => this.deleteFileRows(path))
  }

  private write(task: () => Promise<void>): Promise<void> {
    const run = this.writes.then(task)
    // The caller receives a failure through `run`; later writes must still happen.
    this.writes = run.catch(() => undefined)
    return run
  }

  private async writeFileRows(path: string, hash: string, chunks: StoredChunk[]): Promise<void> {
    await this.deleteRows(path)
    if (chunks.length > 0) {
      await this.addRows(chunks)
    }
    this.manifest.files[path] = hash
    await this.saveManifest()
  }

  private async deleteFileRows(path: string): Promise<void> {
    await this.deleteRows(path)
    delete this.manifest.files[path]
    await this.saveManifest()
  }

  async search(
    vector: number[],
    options: { limit: number; minScore: number },
  ): Promise<SearchHit[]> {
    const table = await this.openChunks()
    if (!table) {
      return []
    }
    const rows = await table
      .query()
      .nearestTo(vector)
      .distanceType("cosine")
      .limit(options.limit)
      .toArray()
    return rows
      .map(toHit)
      .filter((hit) => hit.score >= options.minScore)
  }

  async clear(): Promise<void> {
    const names = await this.db.tableNames()
    if (names.includes(TABLE_NAME)) {
      await this.db.dropTable(TABLE_NAME)
    }
    this.manifest = emptyManifest(this.options)
    await this.saveManifest()
  }

  async close(): Promise<void> {
    this.db.close()
  }

  private async openChunks(): Promise<LanceTable | undefined> {
    const names = await this.db.tableNames()
    if (!names.includes(TABLE_NAME)) {
      return undefined
    }
    return this.db.openTable(TABLE_NAME)
  }

  private async deleteRows(path: string): Promise<void> {
    const table = await this.openChunks()
    if (!table) {
      return
    }
    await table.delete(`path = '${escapeSqlString(path)}'`)
  }

  private async addRows(chunks: StoredChunk[]): Promise<void> {
    const rows = chunks.map(toRow)
    const table = await this.openChunks()
    if (table) {
      await table.add(rows)
      return
    }
    await this.db.createTable(TABLE_NAME, rows)
  }

  private async saveManifest(): Promise<void> {
    await writeAtomically(this.manifestPath, JSON.stringify(this.manifest))
  }
}

function emptyManifest(options: LanceOptions): Manifest {
  return { model: options.model, dimension: options.dimension, files: {} }
}

async function readManifest(path: string): Promise<Manifest | undefined> {
  try {
    return JSON.parse(await readFile(path, "utf8")) as Manifest
  } catch (error) {
    // A damaged manifest (power cut, full disk) is rebuilt; failing on it would leave the index unusable for good.
    if (isMissingFile(error) || error instanceof SyntaxError) {
      return undefined
    }
    throw error
  }
}

function isMissingFile(error: unknown): boolean {
  return error instanceof Error && "code" in error && error.code === "ENOENT"
}

/** Write to a temp file and rename, so a crash never leaves a half-written manifest. */
export async function writeAtomically(path: string, content: string, ops?: ReplaceOps): Promise<void> {
  const temp = `${path}.${process.pid}.tmp`
  await writeFile(temp, content, "utf8")
  await replaceFile(temp, path, ops)
}

function toRow(chunk: StoredChunk) {
  return {
    path: chunk.path,
    startLine: chunk.startLine,
    endLine: chunk.endLine,
    text: chunk.text,
    vector: chunk.vector,
  }
}

function toHit(row: Record<string, unknown>): SearchHit {
  // LanceDB reports cosine distance (1 - similarity), so the score is its complement.
  const distance = Number(row._distance)
  return {
    path: String(row.path),
    startLine: Number(row.startLine),
    endLine: Number(row.endLine),
    text: String(row.text),
    score: 1 - distance,
  }
}
