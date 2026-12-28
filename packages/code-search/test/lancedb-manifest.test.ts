import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdtemp, readFile, readdir, rename as realRename, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { writeAtomically } from "../src/store/lancedb.ts"

let directory: string

beforeEach(async () => {
  directory = await mkdtemp(join(process.env.TMPDIR ?? tmpdir(), "manifest-atomic-"))
})

afterEach(async () => {
  await rm(directory, { recursive: true, force: true })
})

test("the manifest write retries a rename refused with EPERM, as Windows does while a reader holds the file", async () => {
  const path = join(directory, "manifest.json")
  await writeFile(path, "old")
  let calls = 0
  await writeAtomically(path, "new", {
    sleep: async () => {},
    rename: async (from, to) => {
      calls++
      if (calls === 1) throw Object.assign(new Error("EPERM: operation not permitted"), { code: "EPERM" })
      await realRename(from, to)
    },
  })
  expect(calls).toBe(2)
  expect(await readFile(path, "utf8")).toBe("new")
  expect((await readdir(directory)).filter((name) => name.endsWith(".tmp"))).toEqual([])
})
