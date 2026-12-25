import { afterEach, describe, expect, setSystemTime, test } from "bun:test"
import { randomBytes } from "node:crypto"
import http from "node:http"
import { Server } from "../../src/server/server"
import { PtyPaths } from "../../src/server/routes/instance/httpapi/groups/pty"
import { PTY_CONNECT_TICKET_QUERY } from "../../src/server/shared/pty-ticket"
import { resetDatabase } from "../fixture/db"
import { disposeAllInstances, tmpdir } from "../fixture/fixture"

const PASSWORD = "secret"
const USERNAME = "yukioshi"
const TICKET_TTL_MS = 60_000
const auth = { authorization: `Basic ${Buffer.from(`${USERNAME}:${PASSWORD}`).toString("base64")}` }

let listener: Awaited<ReturnType<typeof Server.listen>> | undefined

async function start(password?: string) {
  if (password === undefined) delete process.env.YUKIOSHI_SERVER_PASSWORD
  else process.env.YUKIOSHI_SERVER_PASSWORD = password
  listener = await Server.listen({ hostname: "127.0.0.1", port: 0 })
  return listener.url
}

afterEach(async () => {
  await listener?.stop(true)
  listener = undefined
  delete process.env.YUKIOSHI_SERVER_PASSWORD
  setSystemTime()
  await disposeAllInstances()
  await resetDatabase()
})

async function createPty(base: URL, directory: string) {
  const response = await fetch(new URL(PtyPaths.create, base), {
    method: "POST",
    headers: { ...auth, "content-type": "application/json", "x-yukioshi-directory": directory },
    body: JSON.stringify({ command: "/bin/cat", title: "ticket" }),
  })
  expect(response.status).toBe(200)
  return (await response.json()) as { id: string }
}

async function issueTicket(base: URL, ptyID: string, directory: string) {
  const response = await fetch(new URL(PtyPaths.connectToken.replace(":ptyID", ptyID), base), {
    method: "POST",
    headers: { ...auth, "x-yukioshi-ticket": "1", "x-yukioshi-directory": directory },
  })
  expect(response.status).toBe(200)
  return ((await response.json()) as { ticket: string }).ticket
}

// Returns the status of the WebSocket handshake: 101 when the terminal opens, otherwise the refusal status.
function connect(
  base: URL,
  ptyID: string,
  directory: string,
  query: Record<string, string>,
  headers: Record<string, string> = {},
) {
  const url = new URL(PtyPaths.connect.replace(":ptyID", ptyID), base)
  url.search = new URLSearchParams({ cursor: "-1", directory, ...query }).toString()
  return new Promise<number>((resolve, reject) => {
    const request = http.request(url, {
      headers: {
        connection: "Upgrade",
        upgrade: "websocket",
        "sec-websocket-version": "13",
        "sec-websocket-key": randomBytes(16).toString("base64"),
        ...headers,
      },
    })
    request.on("upgrade", (response, socket) => {
      socket.destroy()
      resolve(response.statusCode ?? 0)
    })
    request.on("response", (response) => {
      response.resume()
      resolve(response.statusCode ?? 0)
    })
    request.on("error", reject)
    request.end()
  })
}

describe("pty connect tickets on the server", () => {
  test("a valid ticket opens the terminal once and is refused when used again", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(PASSWORD))
    const pty = await createPty(base, tmp.path)
    const ticket = await issueTicket(base, pty.id, tmp.path)

    expect(await connect(base, pty.id, tmp.path, { [PTY_CONNECT_TICKET_QUERY]: ticket })).toBe(101)
    expect(await connect(base, pty.id, tmp.path, { [PTY_CONNECT_TICKET_QUERY]: ticket })).toBe(403)
  })

  test("a ticket issued for another terminal is refused", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(PASSWORD))
    const issuedFor = await createPty(base, tmp.path)
    const other = await createPty(base, tmp.path)
    const ticket = await issueTicket(base, issuedFor.id, tmp.path)

    expect(await connect(base, other.id, tmp.path, { [PTY_CONNECT_TICKET_QUERY]: ticket })).toBe(403)
  })

  test("an expired ticket is refused", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(PASSWORD))
    const pty = await createPty(base, tmp.path)
    const ticket = await issueTicket(base, pty.id, tmp.path)

    setSystemTime(Date.now() + TICKET_TTL_MS + 1_000)
    expect(await connect(base, pty.id, tmp.path, { [PTY_CONNECT_TICKET_QUERY]: ticket })).toBe(403)
  })

  test("a ticket from a foreign Origin is refused", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(PASSWORD))
    const pty = await createPty(base, tmp.path)
    const ticket = await issueTicket(base, pty.id, tmp.path)

    expect(
      await connect(base, pty.id, tmp.path, { [PTY_CONNECT_TICKET_QUERY]: ticket }, { origin: "https://evil.example" }),
    ).toBe(403)
  })

  test("without a ticket and without a password the terminal opens", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(undefined))
    const pty = await createPty(base, tmp.path)

    expect(await connect(base, pty.id, tmp.path, {})).toBe(101)
  })

  test("without a ticket and with a password the connect is unauthorized", async () => {
    await using tmp = await tmpdir({ git: true, config: { formatter: false, lsp: false } })
    const base = new URL(await start(PASSWORD))
    const pty = await createPty(base, tmp.path)

    expect(await connect(base, pty.id, tmp.path, {})).toBe(401)
    expect(await connect(base, pty.id, tmp.path, {}, { authorization: auth.authorization })).toBe(101)
  })
})
