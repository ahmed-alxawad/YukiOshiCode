import { expect, test } from "bun:test"
import path from "node:path"
import { isolatedEnv } from "../fixture/environment"
import { tmpdir } from "../fixture/tmpdir"

// The run and attach flags of the terminal program, checked against a stand-in server. Interactive flags
// (-i, attach --mini, -c, -s) need a terminal and are covered by the mini tests.
const cli = path.join(import.meta.dir, "../..")
const program = [process.execPath, `--config=${path.join(cli, "bunfig.toml")}`, "run", path.join(cli, "src/index.ts")]

type Request = { method: string; path: string; body?: unknown; authorization: string | null }

// A server that admits the prompt, then keeps the Session running until the run interrupts it.
function serve(directory: string, login?: { username: string; password: string }) {
  const requests: Request[] = []
  const prompted = Promise.withResolvers<void>()
  const interrupted = Promise.withResolvers<void>()
  const expected = login ? `Basic ${btoa(`${login.username}:${login.password}`)}` : undefined
  const location = { directory, project: { id: "project", directory, canonical: directory } }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    idleTimeout: 0,
    async fetch(request) {
      const url = new URL(request.url)
      const text = await request.text()
      const authorization = request.headers.get("authorization")
      requests.push({
        method: request.method,
        path: url.pathname,
        body: text ? JSON.parse(text) : undefined,
        authorization,
      })
      if (expected !== undefined && authorization !== expected) return new Response("unauthorized", { status: 401 })
      if (url.pathname === "/api/info")
        return Response.json({ version: "test", pid: 0, urls: [], paths: { tmp: directory } })
      if (request.method === "GET" && url.pathname === "/api/location") {
        // The directory asked for (location[directory] in the query) is the one the session works in.
        const asked = url.searchParams.get("location[directory]")
        return Response.json({ ...location, directory: asked ?? directory })
      }
      // The config is a list of entries, which the run reads for the background shell settings.
      if (request.method === "GET" && url.pathname === "/api/config") return Response.json([])
      // Only "review" is a command this server knows: a leading "/review" runs it, "/usage" stays a prompt.
      if (request.method === "GET" && url.pathname === "/api/command") return Response.json({ data: [{ name: "review" }] })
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
              controller.enqueue(
                `data: ${JSON.stringify({ id: "evt_connected", type: "server.connected", data: {} })}\n\n`,
              )
            },
          }),
          { headers: { "content-type": "text/event-stream" } },
        )
      if (url.pathname === "/api/session/ses_1/prompt") {
        prompted.resolve()
        const body = JSON.parse(text)
        return Response.json({
          data: { id: body.id, sessionID: "ses_1", type: "user", time: { created: 1 }, payload: {}, delivery: "steer" },
        })
      }
      if (url.pathname === "/api/session/ses_1/interrupt") {
        interrupted.resolve()
        return Response.json({ interrupted: true })
      }
      if (url.pathname.endsWith("/wait")) return interrupted.promise.then(() => new Response(null, { status: 204 }))
      if (request.method === "GET") return Response.json({ data: [] })
      // Other session requests (model and agent choices) are accepted with no content.
      if (request.method === "POST" && url.pathname.startsWith("/api/session/ses_1/")) return new Response(null, { status: 204 })
      return new Response(null, { status: 404 })
    },
  })
  return { server, requests, prompted: prompted.promise }
}

function start(args: string[], directory: string) {
  return Bun.spawn([...program, ...args], {
    cwd: directory,
    env: isolatedEnv(directory),
    signal: AbortSignal.timeout(25_000),
    killSignal: "SIGKILL",
    stdin: "ignore",
    stdout: "pipe",
    stderr: "pipe",
  })
}

// Every file the run left in its throwaway home, logs included, must not hold the secret.
async function leaks(directory: string, secret: string) {
  for await (const file of new Bun.Glob("**/*").scan({ cwd: directory, dot: true, onlyFiles: true })) {
    const bytes = await Bun.file(path.join(directory, file)).bytes().catch(() => new Uint8Array())
    if (Buffer.from(bytes).includes(secret)) return file
  }
  return undefined
}

async function output(child: ReturnType<typeof start>) {
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(child.stdout).text(),
    new Response(child.stderr).text(),
    child.exited,
  ])
  return { stdout, stderr, text: stdout + stderr, exitCode }
}

// Runs until the prompt is admitted, then stops the run the way Ctrl-C does, and returns what it printed. A run
// that ends before its prompt returns at once, so the test fails on what it printed instead of waiting.
async function untilPrompted(args: string[], directory: string, fake: ReturnType<typeof serve>) {
  const child = start(args, directory)
  const printed = output(child)
  const first = await Promise.race([fake.prompted.then(() => "prompted" as const), printed.then(() => "exited" as const)])
  if (first === "prompted") {
    await Bun.sleep(50)
    child.kill("SIGINT")
  }
  return printed
}

test("run --help recommends YUKIOSHI_SERVER_PASSWORD over -p", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["run", "--help"], directory.path))
  expect(result.text).toContain("Prefer YUKIOSHI_SERVER_PASSWORD")
})

test("run --share is refused in this build", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["run", "--share", "hello"], directory.path))
  expect(result.text).toContain("--share is not available in this build")
  expect(result.exitCode).toBe(1)
})

test("run --command sends the command with its arguments to the server", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    const child = start(["run", "--attach", fake.server.url.toString(), "--command", "review", "main", "branch"], directory.path)
    const result = await output(child)
    const command = fake.requests.find((request) => request.path === "/api/session/ses_1/command")
    expect(command?.body).toMatchObject({ name: "review", text: "main branch", delivery: "steer" })
    expect(result.text).not.toContain("not available in this build")
  } finally {
    await fake.server.stop(true)
  }
})

// The run ends only when its signal times out (25 s), so this test needs more than the default 5 s.
test("run of a leading slash command the server knows sends it as a command", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    const child = start(["run", "--attach", fake.server.url.toString(), "/review", "main", "branch"], directory.path)
    await output(child)
    const command = fake.requests.find((request) => request.path === "/api/session/ses_1/command")
    expect(command?.body).toMatchObject({ name: "review", text: "main branch", delivery: "steer" })
    expect(fake.requests.find((request) => request.path === "/api/session/ses_1/prompt")).toBeUndefined()
  } finally {
    await fake.server.stop(true)
  }
}, 40_000)

test("run of a slash text the server does not know stays the prompt", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    const child = start(["run", "--attach", fake.server.url.toString(), "/usage"], directory.path)
    await output(child)
    const prompt = fake.requests.find((request) => request.path === "/api/session/ses_1/prompt")
    expect(prompt?.body).toMatchObject({ text: "/usage" })
    expect(fake.requests.find((request) => request.path === "/api/session/ses_1/command")).toBeUndefined()
  } finally {
    await fake.server.stop(true)
  }
}, 40_000)

test("run --command refuses the terminal interface", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["run", "-i", "--command", "review"], directory.path))
  expect(result.text).toContain("--mini cannot be used with --command")
  expect(result.exitCode).toBe(1)
})

test("run --attach sends the prompt to that server", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    await untilPrompted(["run", "--attach", fake.server.url.toString(), "hello"], directory.path, fake)
    expect(fake.requests.find((request) => request.path === "/api/session/ses_1/prompt")?.body).toMatchObject({
      text: "hello",
    })
  } finally {
    await fake.server.stop(true)
  }
})

test("run --dir on a remote server is the directory the session works in", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    await untilPrompted(["run", "--attach", fake.server.url.toString(), "--dir", "/remote/project", "hello"], directory.path, fake)
    const created = fake.requests.find((request) => request.method === "POST" && request.path === "/api/session")
    expect(JSON.stringify(created?.body)).toContain("/remote/project")
  } finally {
    await fake.server.stop(true)
  }
})

test("run --dir with a missing local directory says so before anything starts", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["run", "--dir", path.join(directory.path, "missing"), "hello"], directory.path))
  expect(result.text).toContain("Directory not found")
  expect(result.exitCode).toBe(1)
})

test("run --variant needs a model and sends the variant with it", async () => {
  await using directory = await tmpdir()
  const fake = serve(directory.path)
  try {
    await untilPrompted(
      ["run", "--attach", fake.server.url.toString(), "--model", "test/test-model", "--variant", "high", "hello"],
      directory.path,
      fake,
    )
    expect(JSON.stringify(fake.requests)).toContain('"variant":"high"')
  } finally {
    await fake.server.stop(true)
  }
})

test("run -u and -p send the login as basic authentication, and the password appears in no output", async () => {
  await using directory = await tmpdir()
  const secret = "run-secret-5d2e"
  const fake = serve(directory.path, { username: "alice", password: secret })
  try {
    const result = await untilPrompted(
      ["run", "--attach", fake.server.url.toString(), "-u", "alice", "-p", secret, "hello"],
      directory.path,
      fake,
    )
    expect(fake.requests.find((request) => request.path === "/api/session/ses_1/prompt")?.authorization).toBe(
      `Basic ${btoa(`alice:${secret}`)}`,
    )
    expect(result.text).not.toContain(secret)
  } finally {
    await fake.server.stop(true)
  }
})

test("run with a wrong -p fails, and the password it was given is not printed", async () => {
  await using directory = await tmpdir()
  const wrong = "wrong-secret-91ab"
  const fake = serve(directory.path, { username: "yukioshi", password: "right-password" })
  try {
    const result = await output(start(["run", "--attach", fake.server.url.toString(), "-p", wrong, "hello"], directory.path))
    expect(result.exitCode).toBe(1)
    expect(result.text).not.toContain(wrong)
    expect(await leaks(directory.path, wrong)).toBeUndefined()
  } finally {
    await fake.server.stop(true)
  }
})

test("attach --fork needs --continue or --session", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["attach", "http://127.0.0.1:9", "--fork"], directory.path))
  expect(result.text).toContain("--fork requires --continue or --session")
  expect(result.exitCode).toBe(1)
})

test("attach --no-replay and --replay-limit need --mini", async () => {
  await using directory = await tmpdir()
  const noReplay = await output(start(["attach", "http://127.0.0.1:9", "--no-replay"], directory.path))
  expect(noReplay.text).toContain("--no-replay and --replay-limit require --mini")
  const limit = await output(start(["attach", "http://127.0.0.1:9", "--replay-limit", "5"], directory.path))
  expect(limit.text).toContain("--no-replay and --replay-limit require --mini")
  expect(limit.exitCode).toBe(1)
})

test("attach refuses a value that is not a server URL", async () => {
  await using directory = await tmpdir()
  const result = await output(start(["attach", "not a url"], directory.path))
  expect(result.text).toContain("attach needs an http(s) server URL")
  expect(result.exitCode).toBe(1)
})

test("attach -p does not print the password when the login fails", async () => {
  await using directory = await tmpdir()
  const secret = "attach-secret-44c0"
  const fake = serve(directory.path, { username: "yukioshi", password: "right-password" })
  try {
    const result = await output(
      start(["attach", fake.server.url.toString(), "-p", secret, "--session", "ses_1", "--fork"], directory.path),
    )
    expect(result.text).not.toContain(secret)
    expect(result.exitCode).toBe(1)
    expect(await leaks(directory.path, secret)).toBeUndefined()
  } finally {
    await fake.server.stop(true)
  }
})
