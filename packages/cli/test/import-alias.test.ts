import { expect, test } from "bun:test"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { YUKIOSHI_VERSION } from "../src/version"

// `yukioshi import <file>` is the same command as `yukioshi session import <file>`.
const status = () =>
  Response.json({ version: YUKIOSHI_VERSION, pid: process.pid, urls: [], paths: { tmp: "/tmp/yukioshi" } })

function run(args: string[]) {
  const child = Bun.spawn([process.execPath, "run", "src/index.ts", ...args], {
    cwd: path.join(import.meta.dir, ".."),
    stdout: "pipe",
    stderr: "pipe",
  })
  return Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
}

test.concurrent("top-level import reaches the session import and reports an existing session", async () => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "yukioshi-import-alias-"))
  const file = path.join(root, "session.json")
  await fs.writeFile(file, JSON.stringify({ info: { id: "ses_alias" }, messages: [] }))
  const server = Bun.serve({
    port: 0,
    fetch(request) {
      const url = new URL(request.url)
      if (url.pathname === "/api/info") return status()
      if (url.pathname === "/api/location") {
        return Response.json({
          directory: root,
          project: { id: "global", directory: root, canonical: root },
        })
      }
      if (url.pathname === "/api/experimental/session/import") return new Response("Conflict", { status: 409 })
      return new Response("Not found", { status: 404 })
    },
  })

  try {
    const [stdout, stderr, exitCode] = await run(["import", file, "--server", server.url.toString()])
    expect({ exitCode, stdout, stderr }).toEqual({ exitCode: 0, stdout: "", stderr: `Session already exists${os.EOL}` })
  } finally {
    await server.stop(true)
    await fs.rm(root, { recursive: true, force: true })
  }
})

test.concurrent("top-level export is the session export", async () => {
  const [stdout, stderr, exitCode] = await run(["export", "--help"])
  expect({ exitCode, stderr }).toEqual({ exitCode: 0, stderr: "" })
  expect(stdout).toContain("--sanitize")
})
