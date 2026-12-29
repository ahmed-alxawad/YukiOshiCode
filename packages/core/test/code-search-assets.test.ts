import { afterEach, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { mkdtemp, readdir, readFile, rm, stat, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { Effect } from "effect"
import { FetchHttpClient, HttpClient } from "effect/http"
import * as Assets from "@yukioshi/core/indexing/assets"
import type { CodeSearchAsset } from "@yukioshi/core/indexing/assets-bundled"
import { isUnbuilt } from "@yukioshi/core/indexing/index"

const hash = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")
const contents = { "tree-sitter.wasm": Buffer.from("grammar"), "lancedb.node": Buffer.from("binding") }
const packed = Bun.gzipSync(Buffer.concat(Object.values(contents)))
const asset: CodeSearchAsset = {
  version: "9.9.9",
  name: "yukioshi-code-search-test.pack.gz",
  sha256: hash(packed),
  size: packed.byteLength,
  files: Object.entries(contents).map(([name, bytes]) => ({ name, sha256: hash(bytes), size: bytes.byteLength })),
}

const folders: string[] = []
const folder = async () => {
  const made = await mkdtemp(path.join(tmpdir(), "code-search-"))
  folders.push(made)
  return made
}
afterEach(async () => {
  delete process.env[Assets.FILE_ENV]
  delete process.env.YUKIOSHI_TEST_RELEASE_BASE_URL
  delete process.env.YUKIOSHI_UNSAFE_DEV_RELEASE_URL
  await Promise.all(folders.splice(0).map((made) => rm(made, { recursive: true, force: true })))
})

const serve = (body: Uint8Array, status = 200) => {
  const requests: string[] = []
  const server = Bun.serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch: (request) => {
      requests.push(new URL(request.url).pathname)
      return new Response(body.slice(), { status })
    },
  })
  // Other test files of one run may change NODE_ENV, which alone would not be enough then.
  process.env.YUKIOSHI_UNSAFE_DEV_RELEASE_URL = "1"
  process.env.YUKIOSHI_TEST_RELEASE_BASE_URL = `http://127.0.0.1:${server.port}`
  return { requests, stop: () => server.stop(true) }
}

const ensure = (data: string, notices: string[] = []) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const http = yield* HttpClient.HttpClient
      return yield* Assets.ensure({
        asset,
        data,
        http,
        notify: (message) => Effect.sync(() => void notices.push(message)),
      })
    }).pipe(Effect.provide(FetchHttpClient.layer)),
  )

test("downloads the version's file once, says so before, and keeps it to the owner", async () => {
  const server = serve(packed)
  const data = await folder()
  const notices: string[] = []
  const [files] = await Promise.all([ensure(data, notices), ensure(data, notices)])
  expect(await readFile(files["lancedb.node"], "utf8")).toBe("binding")
  if (process.platform !== "win32") expect((await stat(files["lancedb.node"])).mode & 0o077).toBe(0)
  expect(server.requests[0]).toBe(`/releases/download/v9.9.9/${asset.name}`)
  // Each start that still has to download says so; one that finds the files of the other says nothing.
  expect(notices).toHaveLength(server.requests.length)
  expect(notices[0]).toContain("1 MB")
  const before = server.requests.length
  await ensure(data, notices)
  expect(server.requests).toHaveLength(before)
  expect(await readdir(path.join(data, Assets.FOLDER))).toHaveLength(1)

  // A damaged copy is not loaded: it is replaced.
  await writeFile(files["lancedb.node"], "changed")
  await ensure(data)
  expect(await readFile(files["lancedb.node"], "utf8")).toBe("binding")
  server.stop()
})

test("leaves nothing behind when the download is wrong, too large or missing", async () => {
  for (const [body, status] of [
    [Buffer.from(packed).fill(1, packed.byteLength - 4), 200],
    [Buffer.concat([packed, Buffer.from("more")]), 200],
    [Buffer.from("no"), 404],
  ] as const) {
    const server = serve(body, status)
    const data = await folder()
    await expect(ensure(data)).rejects.toThrow("Code search could not be set up")
    expect(await readdir(path.join(data, Assets.FOLDER))).toEqual([])
    server.stop()
  }
})

test("takes a local copy instead of the network, with the same checksum check", async () => {
  const data = await folder()
  const file = path.join(await folder(), "copy")
  process.env[Assets.FILE_ENV] = file
  await writeFile(file, Buffer.alloc(packed.byteLength))
  await expect(ensure(data)).rejects.toThrow("does not match the checksum")
  await writeFile(file, packed)
  const notices: string[] = []
  expect(Object.keys(await ensure(data, notices))).toEqual(Object.keys(contents))
  expect(notices).toEqual([])
})

test("knows the error of a search before the first table exists", () => {
  expect(isUnbuilt(new Error("Table vector does not exist"))).toBe(true)
  expect(isUnbuilt(new Error("401 from the embedder"))).toBe(false)
})
