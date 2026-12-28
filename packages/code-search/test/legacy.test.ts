import { afterEach, beforeEach, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { access, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { findLegacyIndex, removeLegacyIndex, type LegacyTarget } from "../src/legacy"

let base: string
let target: LegacyTarget
let store: string
let cache: string
let name: string

beforeEach(async () => {
  base = await mkdtemp(join(tmpdir(), "legacy-test-"))
  const workspace = join(base, "my-project")
  const dataDirectory = join(base, "data")
  const storageDir = join(dataDirectory, "indexing", "project", "key")
  // Recomputed here on purpose, so the test checks the old name rule and not the module's helpers.
  const hash = createHash("sha256").update(workspace).digest("hex")
  name = `my-project-${hash.slice(0, 16)}`
  store = join(storageDir, "lancedb", name)
  cache = join(storageDir, `roo-index-cache-${hash}.json`)
  target = { workspace, dataDirectory, storageDir }
})

afterEach(async () => {
  await rm(base, { recursive: true, force: true })
})

const exists = (path: string) =>
  access(path).then(
    () => true,
    () => false,
  )

async function file(path: string) {
  await mkdir(dirname(path), { recursive: true })
  await writeFile(path, "x")
}

test("deletes exactly the old store and cache file of this project", async () => {
  const neighbours = [
    join(target.storageDir, "v2", "manifest.json"),
    join(target.storageDir, "lancedb", "other-0123456789abcdef", "data"),
    join(target.storageDir, "roo-index-cache-other.json"),
    join(target.storageDir, "notes.txt"),
    join(target.dataDirectory, "indexing", "project", "another-key", "lancedb", name, "data"),
  ]
  for (const path of [join(store, "data"), cache, ...neighbours]) await file(path)

  const removed = await removeLegacyIndex(target)

  expect(removed).toEqual({ removable: [store, cache], kept: [] })
  expect(await exists(store)).toBe(false)
  expect(await exists(cache)).toBe(false)
  for (const path of neighbours) expect(await exists(path)).toBe(true)
})

test("never deletes from a lancedb.directory the person chose, even inside the data folder", async () => {
  for (const chosen of [join(base, "mine"), join(target.dataDirectory, "mine")]) {
    await file(join(chosen, name, "data"))

    const result = await removeLegacyIndex({ ...target, lancedbDirectory: chosen })

    expect(result.removable).toEqual([])
    expect(result.kept).toEqual([`${join(chosen, name)} (in your lancedb.directory)`])
    expect(await exists(join(chosen, name, "data"))).toBe(true)
  }
})

test("deletes nothing reached through a link, at any level", async () => {
  const levels = [
    join(target.dataDirectory, "indexing"),
    join(target.dataDirectory, "indexing", "project"),
    target.storageDir,
    join(target.storageDir, "lancedb"),
    store,
  ]
  for (const [index, link] of levels.entries()) {
    const outside = join(base, `outside-${index}`)
    const behind = join(outside, store.slice(link.length))
    await file(join(behind, "data"))
    await mkdir(dirname(link), { recursive: true })
    await symlink(outside, link)

    const result = await removeLegacyIndex(target)

    expect(result.removable).toEqual([])
    expect(result.kept.length).toBeGreaterThan(0)
    expect(await exists(join(behind, "data"))).toBe(true)
    await rm(target.dataDirectory, { recursive: true, force: true })
  }
})

test("a link inside the old store is removed without touching what it points to", async () => {
  const precious = join(base, "precious", "keep.txt")
  await file(precious)
  await mkdir(store, { recursive: true })
  await symlink(dirname(precious), join(store, "link"))

  await removeLegacyIndex(target)

  expect(await exists(store)).toBe(false)
  expect(await exists(precious)).toBe(true)
})

test("deletes nothing when the project folder is outside the data folder", async () => {
  const storageDir = join(base, "elsewhere")
  await file(join(storageDir, "lancedb", name, "data"))

  const result = await removeLegacyIndex({ ...target, storageDir })

  expect(result.removable).toEqual([])
  expect(await exists(join(storageDir, "lancedb", name, "data"))).toBe(true)
})

test("only names the old Qdrant collection, and only when there was an old index", async () => {
  expect(await findLegacyIndex({ ...target, qdrant: true })).toEqual({ removable: [], kept: [] })
  await file(cache)

  const result = await findLegacyIndex({ ...target, qdrant: true })

  expect(result.kept).toEqual([`Qdrant collection ws-${name.slice(-16)}`])
})
