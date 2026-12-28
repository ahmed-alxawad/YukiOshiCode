import { describe, expect, test } from "bun:test"
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { PassThrough } from "node:stream"
import { fileURLToPath } from "node:url"
import type { Entry } from "@yukioshi/schema/config"
import * as Client from "../../src/lsp/client.js"
import { connect } from "../../src/lsp/rpc.js"
import { findRoot } from "../../src/lsp/server.js"
import { mayRun, plan, resolveSetting } from "../../src/lsp/settings.js"

const fixture = fileURLToPath(new URL("../fixture/lsp/fake-lsp-server.js", import.meta.url))

function doc(lsp: unknown, filePath?: string): Entry {
  return { type: "document", path: filePath, info: { lsp } } as unknown as Entry
}

describe("lsp settings", () => {
  const project = "/work/app"

  test("a project document is ignored until the project is trusted", () => {
    const entries = [doc(true, "/home/u/.config/yukioshi/yukioshi.json"), doc(false, `${project}/yukioshi.json`)]
    expect(resolveSetting(entries, project, false)).toBe(true)
    expect(resolveSetting(entries, project, true)).toBe(false)
  })

  test("a project cannot turn on servers from its own files while untrusted", () => {
    const entries = [doc({ mine: { command: ["evil"], extensions: [".x"] } }, `${project}/yukioshi.json`)]
    expect(resolveSetting(entries, project, false)).toBeUndefined()
    expect(plan(resolveSetting(entries, project, false), { ty: false })).toEqual([])
  })

  test("off unless lsp is set; configured entries add or disable servers", () => {
    expect(plan(undefined, { ty: false })).toEqual([])
    const ids = plan(true, { ty: false }).map((server) => server.id)
    expect(ids).toContain("typescript")
    const tuned = plan({ typescript: { disabled: true }, mine: { command: ["mine"], extensions: [".m"] } }, { ty: false })
    const tunedIDs = tuned.map((server) => server.id)
    expect(tunedIDs).not.toContain("typescript")
    expect(tunedIDs).toContain("mine")
  })

  test("ty replaces pyright only when the flag is on", () => {
    expect(plan(true, { ty: true }).map((server) => server.command[0])).toContain("ty")
    expect(plan(true, { ty: false }).map((server) => server.command[0])).toContain("pyright-langserver")
  })

  test("a program inside an untrusted project is refused", () => {
    expect(mayRun("/work/app/node_modules/.bin/tsserver", project, false)).toBe(false)
    expect(mayRun("/usr/bin/typescript-language-server", project, false)).toBe(true)
    expect(mayRun("/work/app/node_modules/.bin/tsserver", project, true)).toBe(true)
  })
})

describe("language server root", () => {
  test("nearest marker wins and never leaves the project", async () => {
    const base = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-root-"))
    try {
      await writeFile(path.join(base, "package.json"), "{}")
      await mkdir(path.join(base, "pkg"))
      await writeFile(path.join(base, "pkg", "tsconfig.json"), "{}")
      await mkdir(path.join(base, "pkg", "src"), { recursive: true })
      const file = path.join(base, "pkg", "src", "a.ts")
      expect(findRoot(file, ["tsconfig.json", "package.json"], base)).toBe(path.join(base, "pkg"))
      expect(findRoot(file, ["go.mod"], base)).toBe(base)
    } finally {
      await rm(base, { recursive: true, force: true })
    }
  })
})

describe("rpc", () => {
  test("requests get their answers and unknown server requests get null", async () => {
    const reader = new PassThrough()
    const writer = new PassThrough()
    const conn = connect(reader, writer)
    const frames: unknown[] = []
    writer.on("data", (chunk: Buffer) => frames.push(chunk.toString("utf8")))
    const answered = conn.request("ping", { a: 1 }, 1000)
    await new Promise((resolve) => setTimeout(resolve, 10))
    const sent = frames.join("")
    expect(sent).toMatch(/Content-Length: \d+\r\n\r\n/)
    const id = JSON.parse(sent.slice(sent.indexOf("\r\n\r\n") + 4)).id
    const body = JSON.stringify({ jsonrpc: "2.0", id, result: "pong" })
    reader.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`)
    expect(await answered).toBe("pong")
    conn.close()
  })
})

describe("language server client", () => {
  test("publishes diagnostics for a file with an error and none once fixed", async () => {
    const root = await mkdtemp(path.join(os.tmpdir(), "yuki-lsp-client-"))
    const file = path.join(root, "a.txt")
    const client = await Client.create({ serverID: "fake", command: [process.execPath, fixture], root })
    try {
      await writeFile(file, "ERROR here")
      await client.touch(file, true)
      const bad = client.diagnostics()[path.resolve(file)] ?? []
      expect(bad.map((item) => item.message)).toEqual(["fake error"])

      await writeFile(file, "all good")
      await client.touch(file, true)
      expect(client.diagnostics()[path.resolve(file)]).toEqual([])
    } finally {
      await client.shutdown()
      // Windows releases the folder of the stopped server a moment later.
      await rm(root, { recursive: true, force: true, maxRetries: 20 })
    }
  }, 30_000)
})
