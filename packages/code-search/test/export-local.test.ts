import { Database } from "bun:sqlite"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { exportLanceToLocal, LOCAL_FORMAT } from "../src/store/export-local.ts"
import { openLanceStore } from "../src/store/lancedb.ts"
import type { StoredChunk } from "../src/types.ts"

const DIM = 3
const MODEL = "test-model"

function chunk(path: string, startLine: number, vector: number[], text = `${path}:${startLine}`): StoredChunk {
  return { path, startLine, endLine: startLine + 1, text, vector }
}

describe("LanceDB to local SQLite export", () => {
  let directory: string

  beforeEach(async () => {
    directory = await mkdtemp(join(process.env.TMPDIR ?? tmpdir(), "export-local-"))
  })

  afterEach(async () => {
    await rm(directory, { recursive: true, force: true })
  })

  async function buildLanceIndex(): Promise<string> {
    const source = join(directory, "lance")
    const store = await openLanceStore({ directory: source, dimension: DIM, model: MODEL })
    await store.replaceFile("a.ts", "hash-a", [chunk("a.ts", 1, [1, 0, 0]), chunk("a.ts", 5, [0.5, 0.5, 0])])
    await store.replaceFile("it's/b.ts", "hash-b", [chunk("it's/b.ts", 1, [0, 1, 0])])
    await store.replaceFile("empty.ts", "hash-empty", [])
    await store.close()
    return source
  }

  /** Name, size and modification time of every file in a folder tree, to prove the folder was not changed. */
  async function snapshot(folder: string): Promise<string[]> {
    const entries: string[] = []
    for (const name of (await readdir(folder, { recursive: true })).sort()) {
      const info = await stat(join(folder, name))
      if (info.isFile()) entries.push(`${name} ${info.size} ${info.mtimeMs}`)
    }
    return entries
  }

  test("moves every file and row, with the marker and the vectors as 32-bit floats", async () => {
    const source = await buildLanceIndex()
    const before = await snapshot(source)
    const target = join(directory, "local", "index.sqlite")

    const summary = await exportLanceToLocal({ source, target })

    expect(summary).toEqual({ model: MODEL, dimension: DIM, files: 3, chunks: 3 })
    const db = new Database(target, { readonly: true })
    const meta = Object.fromEntries(
      (db.query("SELECT key, value FROM meta").all() as { key: string; value: string }[]).map((row) => [row.key, row.value]),
    )
    expect(meta).toEqual({ format: LOCAL_FORMAT, model: MODEL, dimension: String(DIM) })
    const files = db.query("SELECT path, hash FROM files ORDER BY path").all()
    expect(files).toEqual([
      { path: "a.ts", hash: "hash-a" },
      { path: "empty.ts", hash: "hash-empty" },
      { path: "it's/b.ts", hash: "hash-b" },
    ])
    const rows = db.query("SELECT path, start_line, end_line, text, vector FROM chunks ORDER BY id").all() as {
      path: string
      start_line: number
      end_line: number
      text: string
      vector: Uint8Array
    }[]
    expect(rows.map((row) => [row.path, row.start_line, row.end_line, row.text])).toEqual([
      ["a.ts", 1, 2, "a.ts:1"],
      ["a.ts", 5, 6, "a.ts:5"],
      ["it's/b.ts", 1, 2, "it's/b.ts:1"],
    ])
    const first = rows[1]!.vector
    expect(first.byteLength).toBe(DIM * 4)
    const view = new DataView(first.buffer, first.byteOffset, first.byteLength)
    expect([0, 1, 2].map((index) => view.getFloat32(index * 4, true))).toEqual([0.5, 0.5, 0])
    db.close()

    expect(await snapshot(source)).toEqual(before)
  })

  test("writes the file with owner-only rights", async () => {
    const source = await buildLanceIndex()
    const target = join(directory, "index.sqlite")

    await exportLanceToLocal({ source, target })

    if (process.platform !== "win32") {
      expect((await stat(target)).mode & 0o777).toBe(0o600)
    }
    expect((await readdir(directory)).filter((name) => name.endsWith(".tmp"))).toEqual([])
  })

  test("refuses to overwrite an existing file", async () => {
    const source = await buildLanceIndex()
    const target = join(directory, "index.sqlite")
    await writeFile(target, "keep me")

    await expect(exportLanceToLocal({ source, target })).rejects.toThrow("already exists")
    expect(await readFile(target, "utf8")).toBe("keep me")
  })

  test("refuses a LanceDB folder without a readable manifest and writes nothing", async () => {
    const source = await buildLanceIndex()
    await writeFile(join(source, "manifest.json"), "")
    const target = join(directory, "index.sqlite")

    await expect(exportLanceToLocal({ source, target })).rejects.toThrow("no readable manifest")
    await expect(stat(target)).rejects.toThrow()
  })
})
