import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { createServer, type Server } from "node:net"
import { join } from "node:path"
import { Connection } from "../src/connection"
import type { AgentsError } from "../src/errors"
import { socketPath } from "../src/socket"
import { makeDataDir, removeDataDir } from "./helpers"

/** The error a promise ends with. Fails the test when it succeeds. */
async function failureOf(pending: Promise<unknown>): Promise<AgentsError> {
  try {
    await pending
  } catch (error) {
    return error as AgentsError
  }
  throw new Error("the call was expected to fail")
}

let dataDir: string
let server: Server | undefined

beforeEach(async () => {
  dataDir = await makeDataDir()
})

afterEach(async () => {
  server?.close()
  server = undefined
  await removeDataDir(dataDir)
})

/** A server that reads the requests and answers with `reply`, or never when it is null. */
function rawServer(reply: string | null): Promise<string> {
  const path = socketPath(dataDir)
  server = createServer((socket) => {
    socket.on("data", () => {
      if (reply !== null) socket.write(reply)
    })
    socket.on("error", () => {})
  })
  return new Promise((resolve) => server?.listen(path, () => resolve(path)))
}

describe("Connection", () => {
  test("reports not_running when nothing listens at the socket", async () => {
    const error = await failureOf(Connection.open(join(dataDir, "missing.sock"), 1000))
    expect(error.code).toBe("not_running")
  })

  test("rejects a call that gets no answer in time", async () => {
    const path = await rawServer(null)
    const connection = await Connection.open(path, 1000)
    const error = await failureOf(connection.call("agents.list", {}, { timeoutMs: 50 }))
    expect(error.code).toBe("timeout")
    connection.close()
  })

  test("rejects a line that is not JSON and closes the connection", async () => {
    const path = await rawServer("this is not json\n")
    const connection = await Connection.open(path, 1000)
    const error = await failureOf(connection.call("agents.list", {}, { timeoutMs: 1000 }))
    expect(error.code).toBe("protocol")
    expect(connection.isOpen).toBe(false)
  })

  test("reports a JSON-RPC error with its code", async () => {
    const path = await rawServer('{"jsonrpc":"2.0","id":1,"error":{"code":-32003,"message":"wrong state"}}\n')
    const connection = await Connection.open(path, 1000)
    const error = await failureOf(connection.call("job.stop", {}, { timeoutMs: 1000 }))
    expect(error.code).toBe("rpc")
    expect(error.rpcCode).toBe(-32003)
    connection.close()
  })

  test("rejects at once when the signal is already aborted", async () => {
    const path = await rawServer(null)
    const connection = await Connection.open(path, 1000)
    const controller = new AbortController()
    controller.abort()
    const error = await failureOf(connection
      .call("agents.list", {}, { timeoutMs: 1000, signal: controller.signal })
      )
    expect(error.code).toBe("aborted")
    connection.close()
  })

  test("cancels a call that is waiting when its signal fires", async () => {
    const path = await rawServer(null)
    const connection = await Connection.open(path, 1000)
    const controller = new AbortController()
    const pending = connection.call("agents.list", {}, { timeoutMs: 1000, signal: controller.signal })
    controller.abort()
    const error = await failureOf(pending)
    expect(error.code).toBe("aborted")
    connection.close()
  })

  test("fails every waiting call when the connection closes", async () => {
    const path = await rawServer(null)
    const connection = await Connection.open(path, 1000)
    const pending = connection.call("agents.list", {}, { timeoutMs: 5000 })
    connection.close()
    const error = await failureOf(pending)
    expect(error.code).toBe("connection_lost")
  })
})
