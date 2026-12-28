import { afterEach, describe, expect, test } from "bun:test"
import net from "node:net"
import { FETCH_TIMEOUT_MS, fetchTimeoutMs, fetchWithTimeout } from "./fetch-timeout.js"

// A server that accepts the connection and never answers, so only the timeout can end the request.
function stalledServer() {
  const sockets = new Set<net.Socket>()
  const server = net.createServer((socket) => {
    sockets.add(socket)
    socket.on("close", () => sockets.delete(socket))
  })
  return new Promise<{ url: string; close: () => Promise<void> }>((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const port = (server.address() as net.AddressInfo).port
      resolve({
        url: `http://127.0.0.1:${port}/file`,
        close: () =>
          new Promise<void>((done) => {
            for (const socket of sockets) socket.destroy()
            server.close(() => done())
          }),
      })
    })
  })
}

const saved = process.env.YUKIOSHI_FETCH_TIMEOUT_MS
afterEach(() => {
  if (saved === undefined) delete process.env.YUKIOSHI_FETCH_TIMEOUT_MS
  else process.env.YUKIOSHI_FETCH_TIMEOUT_MS = saved
})

describe("fetchWithTimeout", () => {
  test("stops a request that gets no response in time", async () => {
    const server = await stalledServer()
    try {
      const started = Date.now()
      await expect(fetchWithTimeout(server.url, {}, 300)).rejects.toThrow("No response from 127.0.0.1")
      expect(Date.now() - started).toBeLessThan(10_000)
    } finally {
      await server.close()
    }
  })

  test("YUKIOSHI_FETCH_TIMEOUT_MS sets the limit when no limit is passed", async () => {
    const server = await stalledServer()
    try {
      process.env.YUKIOSHI_FETCH_TIMEOUT_MS = "200"
      await expect(fetchWithTimeout(server.url)).rejects.toThrow("the request was stopped")
    } finally {
      await server.close()
    }
  })

  test("reads YUKIOSHI_FETCH_TIMEOUT_MS, and ignores a value that is not a positive number", () => {
    expect(FETCH_TIMEOUT_MS).toBe(30_000)
    process.env.YUKIOSHI_FETCH_TIMEOUT_MS = "200"
    expect(fetchTimeoutMs()).toBe(200)
    for (const value of ["abc", "0", "-5", ""]) {
      process.env.YUKIOSHI_FETCH_TIMEOUT_MS = value
      expect(fetchTimeoutMs()).toBe(FETCH_TIMEOUT_MS)
    }
  })

  test("returns the response of a server that answers", async () => {
    const server = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: () => new Response("ok") })
    try {
      const response = await fetchWithTimeout(`http://127.0.0.1:${server.port}/`, {}, 5_000)
      expect(await response.text()).toBe("ok")
    } finally {
      server.stop(true)
    }
  })
})
