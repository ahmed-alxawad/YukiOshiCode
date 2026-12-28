import { expect, test } from "bun:test"
import path from "node:path"
import { isolatedEnv } from "../fixture/environment"
import { tmpdir } from "../fixture/tmpdir"

// `run --input-format stream-json` against a stand-in server: the first prompt is admitted and never finishes, so the
// second line must not be sent, and Ctrl+C (SIGINT) must end the run with 130.
const cli = path.join(import.meta.dir, "../..")
const program = [process.execPath, `--config=${path.join(cli, "bunfig.toml")}`, "run", path.join(cli, "src/index.ts")]

type Request = { method: string; path: string; body?: Record<string, unknown> }

function serve(directory: string) {
  const requests: Request[] = []
  const prompted = Promise.withResolvers<void>()
  const interrupted = Promise.withResolvers<void>()
  const location = { directory, project: { id: "project", directory, canonical: directory } }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    idleTimeout: 0,
    async fetch(request) {
      const url = new URL(request.url)
      const text = await request.text()
      requests.push({ method: request.method, path: url.pathname, body: text ? JSON.parse(text) : undefined })
      if (url.pathname === "/api/info")
        return Response.json({ version: "test", pid: 0, urls: [], paths: { tmp: directory } })
      if (request.method === "GET" && url.pathname === "/api/location") return Response.json(location)
      if (request.method === "GET" && url.pathname === "/api/config") return Response.json([])
      if (request.method === "GET" && url.pathname === "/api/command") return Response.json({ data: [] })
      if (request.method === "POST" && url.pathname === "/api/session")
        return Response.json({
          data: {
            id: "ses_1",
            projectID: "project",
            location: { directory },
            cost: 0,
            tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
            time: { created: 1, updated: 1 },
          },
        })
      if (url.pathname === "/api/event")
        return new Response(
          new ReadableStream({
            start(controller) {
              controller.enqueue(`data: ${JSON.stringify({ id: "evt_connected", type: "server.connected", data: {} })}\n\n`)
            },
          }),
          { headers: { "content-type": "text/event-stream" } },
        )
      if (url.pathname === "/api/session/ses_1/prompt") {
        prompted.resolve()
        const body = requests.at(-1)!.body!
        return Response.json({
          data: { id: body.id, sessionID: "ses_1", type: "user", time: { created: 1 }, payload: {}, delivery: "steer" },
        })
      }
      if (url.pathname === "/api/session/ses_1/interrupt") {
        interrupted.resolve()
        return Response.json({ interrupted: true })
      }
      // The run waits for its Session to go idle; this server never says so, until the run is interrupted.
      if (url.pathname.endsWith("/wait")) return interrupted.promise.then(() => new Response(null, { status: 204 }))
      if (request.method === "GET") return Response.json({ data: [] })
      if (request.method === "POST" && url.pathname.startsWith("/api/session/ses_1/")) return new Response(null, { status: 204 })
      return new Response(null, { status: 404 })
    },
  })
  return { server, requests, prompted: prompted.promise }
}

test("run --input-format stream-json sends one prompt at a time with the command's mode, and Ctrl+C stops it", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    const child = Bun.spawn(
      [...program, "run", "--attach", fake.server.url.toString(), "--input-format", "stream-json", "--mode", "plan"],
      {
        cwd: directory.path,
        env: isolatedEnv(directory.path),
        signal: AbortSignal.timeout(25_000),
        killSignal: "SIGKILL",
        stdin: "pipe",
        stdout: "pipe",
        stderr: "pipe",
      },
    )
    child.stdin.write('{"prompt":"first"}\n{"prompt":"second"}\n')
    child.stdin.end()
    await fake.prompted
    await Bun.sleep(50)
    child.kill("SIGINT")
    const exitCode = await child.exited
    const prompts = fake.requests.filter((request) => request.path === "/api/session/ses_1/prompt")
    const mode = fake.requests.findIndex((request) => request.body?.mode === "plan")
    expect(mode).toBeGreaterThanOrEqual(0)
    expect(prompts.map((request) => request.body?.text)).toEqual(["first"])
    expect(mode).toBeLessThan(fake.requests.indexOf(prompts[0]!))
    expect(exitCode).toBe(130)
  } finally {
    fake.server.stop(true)
  }
})

test("run --input-format stream-json refuses a bad line before any prompt is sent", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    const child = Bun.spawn([...program, "run", "--attach", fake.server.url.toString(), "--input-format", "stream-json"], {
      cwd: directory.path,
      env: isolatedEnv(directory.path),
      signal: AbortSignal.timeout(25_000),
      killSignal: "SIGKILL",
      stdin: "pipe",
      stdout: "pipe",
      stderr: "pipe",
    })
    child.stdin.write('{"prompt":"first","auto":true}\n')
    child.stdin.end()
    const [stderr, exitCode] = [await new Response(child.stderr).text(), await child.exited]
    expect(exitCode).toBe(1)
    expect(stderr).toContain("line 1: each line must be a JSON object")
    expect(fake.requests.some((request) => request.path.endsWith("/prompt"))).toBe(false)
  } finally {
    fake.server.stop(true)
  }
})
