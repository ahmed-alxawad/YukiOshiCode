import { afterEach, beforeEach, expect, spyOn, test } from "bun:test"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { openCodeSearch } from "../src"

let root: string
let storageDir: string

beforeEach(async () => {
  root = await mkdtemp(join(tmpdir(), "code-search-root-"))
  storageDir = await mkdtemp(join(tmpdir(), "code-search-store-"))
  await writeFile(join(root, "a.ts"), "export const alpha = 'first letter of the alphabet'\n")
})

afterEach(async () => {
  await rm(root, { recursive: true, force: true })
  await rm(storageDir, { recursive: true, force: true })
})

test("indexes into LanceDB and finds the chunk, with a fake Ollama server", async () => {
  const fake = async (_url: unknown, init?: RequestInit) => {
    const { input } = JSON.parse(String(init?.body)) as { input: string[] }
    return Response.json({ embeddings: input.map(() => [1, 0, 0]) })
  }
  const fetchSpy = spyOn(globalThis, "fetch").mockImplementation(fake as typeof fetch)
  try {
    const search = await openCodeSearch({ root, storageDir, provider: "ollama", model: "tiny", watch: false })
    await search.start()
    const hits = await search.search("alphabet", 5)
    expect(hits.map((hit) => hit.path)).toEqual(["a.ts"])
    await search.dispose()
  } finally {
    fetchSpy.mockRestore()
  }
})
