import { expect, test } from "bun:test"
import path from "node:path"
import { isolatedEnv } from "./fixture/environment"
import { tmpdir } from "./fixture/tmpdir"

// `models` against a stand-in server.
const cli = path.join(import.meta.dir, "..")
const program = [process.execPath, `--config=${path.join(cli, "bunfig.toml")}`, "run", path.join(cli, "src/index.ts")]

async function models(args: string[]) {
  await using tmp = await tmpdir()
  const requests: string[] = []
  const location = { directory: tmp.path, project: { id: "project", directory: tmp.path, canonical: tmp.path } }
  using server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url)
      requests.push(`${request.method} ${url.pathname}`)
      if (url.pathname === "/api/info")
        return Response.json({ version: "test", pid: 0, urls: [], paths: { tmp: tmp.path } })
      if (url.pathname === "/api/plugin") return Response.json({ location, data: [{ id: "one" }] })
      if (url.pathname === "/api/model/refresh") return new Response(null, { status: 204 })
      if (url.pathname === "/api/model")
        return Response.json({
          location,
          data: [
            { id: "b", providerID: "two" },
            { id: "a", providerID: "one" },
          ],
        })
      return new Response(null, { status: 404 })
    },
  })
  const child = Bun.spawn([...program, "models", ...args, "--server", server.url.href], {
    cwd: tmp.path,
    env: isolatedEnv(tmp.path),
    stdout: "pipe",
    stderr: "pipe",
  })
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { stdout, stderr, code, requests }
}

test("models <provider> lists only that provider, with --verbose the details", async () => {
  const result = await models(["one", "--verbose"])
  expect(result.code).toBe(0)
  expect(result.stdout.startsWith("one/a")).toBe(true)
  expect(result.stdout).toContain('"providerID": "one"')
  expect(result.stdout).not.toContain("two/b")
  expect(result.requests).not.toContain("POST /api/model/refresh")
}, 120_000)

test("models refuses an unknown provider", async () => {
  const result = await models(["nobody"])
  expect(result.code).not.toBe(0)
  expect(result.stderr).toContain("Provider not found: nobody")
}, 120_000)

test("models --refresh asks the server to refresh before listing", async () => {
  const result = await models(["--refresh"])
  expect(result.code).toBe(0)
  expect(result.stdout).toContain("two/b")
  expect(result.requests.indexOf("POST /api/model/refresh")).toBeGreaterThan(-1)
  expect(result.requests.indexOf("POST /api/model/refresh")).toBeLessThan(result.requests.indexOf("GET /api/model"))
}, 120_000)
