import { afterEach, beforeEach, expect, test } from "bun:test"
import { chmod, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { CodeSearch } from "../src/engine"
import { createFileFilter, listFiles, readIndexable } from "../src/scan"
import type { Embedder, StoredChunk, VectorStore } from "../src/types"

// Permission bits do not stop root, so these cases cannot be produced there.
const isRoot = process.getuid?.() === 0

let root: string

beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "code-search-unreadable-"))
  await writeFile(join(root, "ok.ts"), "export const ok = 1\n")
})

afterEach(async () => {
  await Bun.spawn(["chmod", "-R", "u+rwX", root]).exited
  await rm(root, { recursive: true, force: true })
})

const embedder: Embedder = { model: "fake", embed: async (texts) => texts.map(() => [1, 0]) }

function memoryStore() {
  const files = new Map<string, string>()
  const store: VectorStore = {
    fileHashes: async () => new Map(files),
    replaceFile: async (path: string, hash: string, _chunks: StoredChunk[]) => void files.set(path, hash),
    removeFile: async (path) => void files.delete(path),
    search: async () => [],
    clear: async () => files.clear(),
    close: async () => {},
  }
  return { files, store }
}

async function lockedEntries() {
  await writeFile(join(root, "secret.ts"), "export const secret = 1\n")
  await chmod(join(root, "secret.ts"), 0o000)
  await mkdir(join(root, "locked"))
  await writeFile(join(root, "locked", "inner.ts"), "export const inner = 1\n")
  await chmod(join(root, "locked"), 0o000)
  await symlink(join(root, "nowhere"), join(root, "broken.ts"))
}

for (const watch of [false, true]) {
  test.skipIf(isRoot)(`unreadable entries are skipped and named in the status (watch ${watch})`, async () => {
    await lockedEntries()
    const { files, store } = memoryStore()
    const search = new CodeSearch(root, embedder, store, { watch, retryDelayMs: 0 })

    await search.start()

    expect([...files.keys()]).toEqual(["ok.ts"])
    expect(search.status().state).toBe("indexed")
    expect(search.status().message).toBe("Skipped, no permission to read: locked, secret.ts")
    await search.dispose()
  })
}

test.skipIf(isRoot)("a folder with an unreadable ignore file is left out entirely", async () => {
  await mkdir(join(root, "sub"))
  await writeFile(join(root, "sub", "private.ts"), "export const key = 1\n")
  await writeFile(join(root, "sub", ".gitignore"), "private.ts\n")
  await chmod(join(root, "sub", ".gitignore"), 0o000)
  const skipped: string[] = []
  const filter = await createFileFilter(root, undefined, (path) => skipped.push(path))

  expect(await listFiles(root, filter)).toEqual(["ok.ts"])
  expect(skipped).toContain("sub")
})

test("a folder deleted while scanning is not an error", async () => {
  await mkdir(join(root, "gone"))
  await writeFile(join(root, "gone", "a.ts"), "x\n")
  const filter = await createFileFilter(root)
  const deleting = {
    ...filter,
    // Deletes the folder between being listed and being read.
    allowsDirectory: (path: string) => {
      require("node:fs").rmSync(join(root, path), { recursive: true, force: true })
      return filter.allowsDirectory(path)
    },
  }

  expect(await listFiles(root, deleting)).toEqual(["ok.ts"])
  expect(await readIndexable(root, "gone/a.ts")).toBeUndefined()
})
