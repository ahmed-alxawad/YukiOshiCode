import { afterEach, beforeEach, expect, test } from "bun:test"
import { mkdir, mkdtemp, realpath, rename, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { watchWorkspace, type WorkspaceWatch } from "../src/watch"

let root: string
let watch: WorkspaceWatch | undefined
let changed: string[]
let rescans: number
let errors: Error[]

beforeEach(async () => {
  root = await realpath(await mkdtemp(join(tmpdir(), "code-search-watch-")))
  await mkdir(join(root, "lib"))
  await writeFile(join(root, "lib", "a.ts"), "export const a = 1\n")
  changed = []
  rescans = 0
  errors = []
  watch = await watchWorkspace({
    root,
    accepts: (path) => path.endsWith(".ts"),
    acceptsDirectory: () => true,
    onChange: (paths) => changed.push(...paths),
    onRescan: () => rescans++,
    onError: (error) => errors.push(error),
  })
})

afterEach(async () => {
  await watch?.close()
  await rm(root, { recursive: true, force: true })
})

async function until(condition: () => boolean) {
  for (let attempt = 0; attempt < 100 && !condition(); attempt++) await Bun.sleep(50)
}

test("reports a changed source file", async () => {
  await writeFile(join(root, "new.ts"), "export const b = 2\n")
  await until(() => changed.includes("new.ts"))

  expect(changed).toContain("new.ts")
  expect(errors).toEqual([])
})

test("asks for a rescan when a directory is moved", async () => {
  await rename(join(root, "lib"), join(root, "moved"))
  await until(() => rescans > 0)

  expect(rescans).toBeGreaterThan(0)
})

test("asks for a rescan when an ignore file changes", async () => {
  await writeFile(join(root, ".yukioshiignore"), "lib/\n")
  await until(() => rescans > 0)

  expect(rescans).toBeGreaterThan(0)
})

test("asks for a rescan when a kilo code ignore file changes", async () => {
  await writeFile(join(root, ".kilocodeignore"), "lib/\n")
  await until(() => rescans > 0)

  expect(rescans).toBeGreaterThan(0)
})
