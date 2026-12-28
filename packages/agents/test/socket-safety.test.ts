import { chmodSync, symlinkSync } from "node:fs"
import { mkdir, rm } from "node:fs/promises"
import { join } from "node:path"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { Connection } from "../src/connection"
import { AgentsError } from "../src/errors"
import { checkSocketSafe, socketPath } from "../src/socket"
import { makeDataDir, removeDataDir } from "./helpers"

let dataDir: string
let listeners: { stop(closeActive?: boolean): void }[] = []

beforeEach(async () => {
  dataDir = await makeDataDir()
})

afterEach(async () => {
  for (const listener of listeners.splice(0)) listener.stop(true)
  await removeDataDir(dataDir)
})

/** Binds a Unix socket at the backend's path, as a running backend would. */
function listenAt(path: string): void {
  listeners.push(Bun.listen({ unix: path, socket: { data() {} } }))
}

async function expectUnsafe(path: string): Promise<AgentsError> {
  const error = await checkSocketSafe(path).then(
    () => undefined,
    (caught: unknown) => caught,
  )
  expect(error).toBeInstanceOf(AgentsError)
  expect((error as AgentsError).code).toBe("unsafe_socket")
  return error as AgentsError
}

describe.skipIf(process.platform === "win32")("the backend socket is the user's own", () => {
  test("a socket in the user's own folder is used", async () => {
    listenAt(socketPath(dataDir))
    await checkSocketSafe(socketPath(dataDir))
  })

  test("a missing socket is left to the connect, which says that no backend runs", async () => {
    await checkSocketSafe(socketPath(dataDir))
  })

  test("a folder that other users can write to is refused", async () => {
    listenAt(socketPath(dataDir))
    chmodSync(join(dataDir, "agents"), 0o777)
    const error = await expectUnsafe(socketPath(dataDir))
    expect(error.message).toContain("written by other users")
  })

  test("a folder that is a link is refused", async () => {
    const real = join(dataDir, "real")
    await mkdir(real, { mode: 0o700 })
    await rm(join(dataDir, "agents"), { recursive: true, force: true })
    symlinkSync(real, join(dataDir, "agents"))
    listenAt(join(real, "agentd.sock"))
    await expectUnsafe(socketPath(dataDir))
  })

  test("a socket path that is a link is refused", async () => {
    listenAt(socketPath(dataDir))
    const socket = socketPath(dataDir)
    listeners.splice(0).forEach((listener) => listener.stop(true))
    await rm(socket, { force: true })
    symlinkSync("/dev/null", socket)
    const error = await expectUnsafe(socket)
    expect(error.message).toContain("link")
  })

  test("Connection.open refuses before it connects", async () => {
    chmodSync(join(dataDir, "agents"), 0o777)
    const error = await Connection.open(socketPath(dataDir), 1000).then(
      () => undefined,
      (caught: unknown) => caught,
    )
    expect((error as AgentsError).code).toBe("unsafe_socket")
  })
})
